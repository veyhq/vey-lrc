#include "lrc_providers.h"
#include <ctype.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static bool non_ws(const char *s) {
    if (!s) return false;
    while (*s) { if (!isspace((unsigned char)*s)) return true; s++; }
    return false;
}

static yyjson_doc *parse_jsonp(const char *data, size_t len, const char *provider, char *err, size_t err_cap) {
    if (!data || len == 0) return NULL;
    const char *s = data;
    while (len > 0 && isspace((unsigned char)*s)) { s++; len--; }
    while (len > 0 && isspace((unsigned char)s[len - 1])) len--;
    if (len >= 9 && strncmp(s, "callback(", 9) == 0) { s += 9; len -= 9; }
    else if (len >= 6 && strncmp(s, "jsonp(", 6) == 0) { s += 6; len -= 6; }
    else if (len >= 18 && strncmp(s, "MusicJsonCallback(", 18) == 0) { s += 18; len -= 18; }
    if (len >= 2 && s[len - 2] == ')' && s[len - 1] == ';') len -= 2;
    else if (len >= 1 && s[len - 1] == ')') len -= 1;
    yyjson_doc *doc = yyjson_read(s, len, 0);
    if (!doc && err && err_cap) snprintf(err, err_cap, "%s: invalid JSON", provider);
    return doc;
}

/* --------------------------------------------------------------- KuGou */
static fw_status kugou_get_json(lrc_http_ctx *ctx, const char *url, yyjson_doc **out_doc, char *err, size_t err_cap) {
    fw_buf body; int code = 0;
    fw_status st = lrc_http_get_text(ctx->client, url, NULL, 0, "kugou", 2 * 1024 * 1024, ctx->cancel_flag, &body, &code, err, err_cap);
    if (st != FW_OK) { fw_buf_free(&body); return st; }
    if (code < 200 || code >= 300) {
        fw_buf_free(&body);
        if (err && err_cap) snprintf(err, err_cap, "search HTTP %d", code);
        return FW_ERR_HTTP;
    }
    *out_doc = parse_jsonp(body.data, body.len, "kugou", err, err_cap);
    fw_buf_free(&body);
    return *out_doc ? FW_OK : FW_ERR_PARSE;
}

static fw_status kugou_download_raw(lrc_http_ctx *ctx, const char *id, const char *accesskey, const char *fmt, char **out_text) {
    *out_text = NULL;
    const char *ks[6] = { "fmt", "charset", "client", "ver", "id", "accesskey" };
    const char *vs[6] = { fmt, "utf8", "pc", "1", id, accesskey };
    char *url = lrc_url_with_query("https://lyrics.kugou.com/download", ks, vs, 6, false);
    yyjson_doc *doc = NULL; char err[128];
    fw_status st = kugou_get_json(ctx, url, &doc, err, sizeof(err));
    free(url);
    if (st != FW_OK || !doc) return st;

    const char *content = fw_json_str(yyjson_doc_get_root(doc), "content");
    if (!content || !content[0]) { yyjson_doc_free(doc); return FW_OK; }

    fw_buf dec; fw_buf_init(&dec);
    if (!fw_base64_decode(&dec, content, strlen(content))) {
        fw_buf_free(&dec); yyjson_doc_free(doc); return FW_ERR_PARSE;
    }
    yyjson_doc_free(doc);
    if (dec.len > 2 * 1024 * 1024) { fw_buf_free(&dec); return FW_ERR_TOO_LARGE; }

    if (dec.len > 4 && memcmp(dec.data, "krc", 3) == 0) {
        st = lrc_kugou_decrypt_krc((const uint8_t *)dec.data, dec.len, out_text, NULL);
        fw_buf_free(&dec);
        return st;
    }
    if (dec.len >= 2 && (uint8_t)dec.data[0] == 0x78 && ((uint8_t)dec.data[1] == 0x9C || (uint8_t)dec.data[1] == 0xDA)) {
        fw_buf inf; fw_buf_init(&inf);
        st = fw_zlib_inflate((const uint8_t *)dec.data, dec.len, false, 2 * 1024 * 1024, &inf);
        fw_buf_free(&dec);
        if (st == FW_OK) *out_text = fw_buf_take(&inf, NULL);
        else fw_buf_free(&inf);
        return st;
    }
    *out_text = fw_buf_take(&dec, NULL);
    return FW_OK;
}

fw_status lrc_fetch_kugou(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap) {
    if (!ctx || !q || !out) return FW_ERR_INVALID;
    if (!non_ws(q->title) || !non_ws(q->artist)) return FW_OK;

    fw_buf kw; fw_buf_init(&kw);
    fw_buf_printf(&kw, "%s - %s", q->title, q->artist);
    char *ekw = lrc_encode_path_seg(kw.data);
    fw_buf_free(&kw);
    fw_buf surl; fw_buf_init(&surl);
    fw_buf_printf(&surl, "https://mobileservice.kugou.com/api/v3/search/song?version=9108&plat=0&pagesize=8&showtype=0&keyword=%s", ekw ? ekw : "");
    free(ekw);

    yyjson_doc *sdoc = NULL;
    fw_status st = kugou_get_json(ctx, surl.data, &sdoc, err, err_cap);
    fw_buf_free(&surl);
    if (st != FW_OK || !sdoc) return st;

    char *wtitle = lrc_normalize(q->title);
    char *wartist = lrc_normalize(q->artist);

    char hashes[3][36] = {0};
    size_t nhash = 0;
    yyjson_val *songs = yyjson_ptr_get(yyjson_doc_get_root(sdoc), "/data/info");
    if (songs && yyjson_is_arr(songs)) {
        for (int exact = 1; exact >= 0 && nhash < 3; exact--) {
            size_t idx, max; yyjson_val *song;
            yyjson_arr_foreach(songs, idx, max, song) {
                if (idx >= 8 || nhash >= 3) break;
                char *stitle = lrc_normalize(fw_json_str(song, "songname"));
                char *sart   = lrc_normalize(fw_json_str(song, "singername"));
                bool tok = stitle && wtitle && strcmp(stitle, wtitle) == 0;
                bool aok = false;
                if (sart && wartist) {
                    if (exact) aok = strcmp(sart, wartist) == 0;
                    else aok = sart[0] && (strstr(sart, wartist) || strstr(wartist, sart));
                }
                free(stitle); free(sart);
                if (!tok || !aok) continue;
                double dsec = 0.0;
                if (q->has_duration_ms && fw_json_f64(song, "duration", &dsec)) {
                    if (fabs(dsec * 1000.0 - (double)q->duration_ms) > 8000.0) continue;
                }
                const char *h = fw_json_str(song, "hash");
                if (!h || strlen(h) != 32) continue;
                bool hex_ok = true;
                for (int k = 0; k < 32; k++) if (!isxdigit((unsigned char)h[k])) { hex_ok = false; break; }
                if (!hex_ok) continue;
                bool dup = false;
                for (size_t k = 0; k < nhash; k++) if (strcmp(hashes[k], h) == 0) { dup = true; break; }
                if (!dup) snprintf(hashes[nhash++], 36, "%s", h);
            }
        }
    }
    yyjson_doc_free(sdoc);

    char ids[3][64] = {0}, keys[3][512] = {0};
    size_t npicks = 0;
    for (size_t i = 0; i < nhash; i++) {
        const char *ks[4] = { "ver", "man", "client", "hash" };
        const char *vs[4] = { "1", "yes", "pc", hashes[i] };
        char *u = lrc_url_with_query("https://lyrics.kugou.com/search", ks, vs, 4, false);
        yyjson_doc *cdoc = NULL; char e2[64];
        if (u && kugou_get_json(ctx, u, &cdoc, e2, sizeof(e2)) == FW_OK && cdoc) {
            yyjson_val *cand = yyjson_arr_get_first(yyjson_obj_get(yyjson_doc_get_root(cdoc), "candidates"));
            if (cand) {
                uint64_t idn = 0;
                const char *ids_s = fw_json_str(cand, "id");
                const char *ak = fw_json_str(cand, "accesskey");
                if (ak && ak[0] && strlen(ak) < 512) {
                    if (fw_json_u64(cand, "id", &idn)) snprintf(ids[npicks], 64, "%llu", (unsigned long long)idn);
                    else if (ids_s && ids_s[0]) snprintf(ids[npicks], 64, "%s", ids_s);
                    if (ids[npicks][0]) {
                        snprintf(keys[npicks], 512, "%s", ak);
                        npicks++;
                    }
                }
            }
            yyjson_doc_free(cdoc);
        }
        free(u);
    }

    if (npicks == 0) {
        char *ek = lrc_encode_path_seg(kw.data ? kw.data : "");
        /* Rebuild keyword since kw was freed above */
        fw_buf kw2; fw_buf_init(&kw2); fw_buf_printf(&kw2, "%s - %s", q->title, q->artist);
        free(ek); ek = lrc_encode_path_seg(kw2.data); fw_buf_free(&kw2);
        fw_buf u2; fw_buf_init(&u2);
        fw_buf_printf(&u2, "https://lyrics.kugou.com/search?ver=1&man=yes&client=pc&keyword=%s", ek ? ek : "");
        free(ek);
        if (q->has_duration_ms) fw_buf_printf(&u2, "&duration=%llu", (unsigned long long)q->duration_ms);
        yyjson_doc *cdoc = NULL; char e2[64];
        if (kugou_get_json(ctx, u2.data, &cdoc, e2, sizeof(e2)) == FW_OK && cdoc) {
            yyjson_val *arr = yyjson_obj_get(yyjson_doc_get_root(cdoc), "candidates");
            if (arr && yyjson_is_arr(arr)) {
                size_t idx, max; yyjson_val *c;
                yyjson_arr_foreach(arr, idx, max, c) {
                    const char *cs = fw_json_str(c, "song");
                    const char *ca = fw_json_str(c, "singer");
                    bool sok = !non_ws(cs);
                    if (!sok) { char *ns = lrc_normalize(cs); sok = ns && wtitle && strcmp(ns, wtitle) == 0; free(ns); }
                    bool aok = !non_ws(ca);
                    if (!aok) { char *na = lrc_normalize(ca); aok = na && wartist && (strstr(na, wartist) || strstr(wartist, na)); free(na); }
                    if (!sok || !aok) continue;
                    const char *ak = fw_json_str(c, "accesskey");
                    uint64_t idn = 0; const char *ids_s = fw_json_str(c, "id");
                    if (ak && ak[0] && strlen(ak) < 512) {
                        if (fw_json_u64(c, "id", &idn)) snprintf(ids[0], 64, "%llu", (unsigned long long)idn);
                        else if (ids_s && ids_s[0]) snprintf(ids[0], 64, "%s", ids_s);
                        if (ids[0][0]) { snprintf(keys[0], 512, "%s", ak); npicks = 1; break; }
                    }
                }
            }
            yyjson_doc_free(cdoc);
        }
        fw_buf_free(&u2);
    }

    free(wtitle); free(wartist);

    for (size_t i = 0; i < npicks && i < 2; i++) {
        static const char *FMTS[2] = { "krc", "lrc" };
        for (int f = 0; f < 2; f++) {
            char *raw = NULL;
            if (kugou_download_raw(ctx, ids[i], keys[i], FMTS[f], &raw) == FW_OK && raw && raw[0]) {
                size_t before = out->count;
                lrc_one("kugou", raw, q->title, q->artist, q->album, out);
                free(raw);
                if (out->count > before) {
                    for (size_t k = before; k < out->count; k++) {
                        char surl2[256];
                        snprintf(surl2, sizeof(surl2), "https://lyrics.kugou.com/download?fmt=%s&id=%s", FMTS[f], ids[i]);
                        free(out->items[k].source_url);
                        out->items[k].source_url = fw_strdup(surl2);
                    }
                    break;
                }
            } else {
                free(raw);
            }
        }
    }
    return FW_OK;
}

/* --------------------------------------------------------------- QQ Music */
static bool qq_decode_content(const char *encoded, char **out_qrc) {
    *out_qrc = NULL;
    if (!encoded || !encoded[0]) return false;
    /* Hex 3DES QRC vs plain/XML vs base64 */
    size_t len = strlen(encoded);
    bool all_hex = len >= 16 && (len % 16) == 0;
    for (size_t i = 0; i < len && all_hex; i++) if (!isxdigit((unsigned char)encoded[i])) all_hex = false;

    char *plain = NULL; size_t plen = 0;
    if (all_hex) {
        if (lrc_qq_decrypt_qrc_hex(encoded, len, &plain, &plen) != FW_OK) return false;
    } else if (strstr(encoded, "<QrcInfos") || strstr(encoded, "<Lyric_") || strchr(encoded, '[')) {
        plain = fw_strdup(encoded); plen = len;
    } else {
        fw_buf b; fw_buf_init(&b);
        if (fw_base64_decode(&b, encoded, len) && b.data && b.len > 0) {
            plain = fw_buf_take(&b, &plen);
        } else {
            fw_buf_free(&b);
            plain = fw_strdup(encoded); plen = len;
        }
    }
    if (!plain) return false;
    if (strstr(plain, "LyricContent=\"")) {
        bool ok = (lrc_qq_process_lyric_content(plain, plen, out_qrc, NULL) == FW_OK);
        free(plain);
        return ok;
    }
    *out_qrc = plain;
    return true;
}

fw_status lrc_fetch_qqmusic(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap) {
    if (!ctx || !q || !out) return FW_ERR_INVALID;
    if (!non_ws(q->title) || !non_ws(q->artist)) return FW_OK;

    fw_http_header qq_hdr[1] = { { "Referer", "https://y.qq.com/" } };
    fw_buf kw; fw_buf_init(&kw);
    fw_buf_printf(&kw, "%s %s", q->title, q->artist);
    const char *terms[2] = { kw.data, q->title };
    yyjson_doc *sdoc = NULL;
    for (int ti = 0; ti < 2; ti++) {
        const char *ks[2] = { "format", "key" };
        const char *vs[2] = { "json", terms[ti] };
        char *u = lrc_url_with_query("https://c.y.qq.com/splcloud/fcgi-bin/smartbox_new.fcg", ks, vs, 2, false);
        fw_buf body; int code = 0;
        fw_status st = lrc_http_get_text(ctx->client, u, qq_hdr, 1, "qqmusic", 2 * 1024 * 1024, ctx->cancel_flag, &body, &code, err, err_cap);
        free(u);
        if (st != FW_OK || code < 200 || code >= 300) { fw_buf_free(&body); fw_buf_free(&kw); return (st == FW_OK) ? FW_ERR_HTTP : st; }
        sdoc = parse_jsonp(body.data, body.len, "qqmusic", err, err_cap);
        fw_buf_free(&body);
        if (!sdoc) { fw_buf_free(&kw); return FW_ERR_PARSE; }
        yyjson_val *items = yyjson_ptr_get(yyjson_doc_get_root(sdoc), "/data/song/itemlist");
        if (items && yyjson_is_arr(items) && yyjson_arr_size(items) > 0) break;
        yyjson_doc_free(sdoc); sdoc = NULL;
    }
    fw_buf_free(&kw);
    if (!sdoc) return FW_OK;

    char *wtitle = lrc_normalize(q->title);
    char *sb_t = lrc_strip_parens(q->title);
    char *wbtitle = lrc_normalize(sb_t);
    free(sb_t);
    char *wartist = lrc_normalize(q->artist);

    yyjson_val *songs = yyjson_ptr_get(yyjson_doc_get_root(sdoc), "/data/song/itemlist");
    yyjson_val *cands[16]; int exact_flag[16]; size_t nc = 0;
    size_t idx, max; yyjson_val *song;
    yyjson_arr_foreach(songs, idx, max, song) {
        if (nc >= 16) break;
        const char *rt = fw_json_str(song, "name"); if (!rt) rt = fw_json_str(song, "songname");
        char *nt = lrc_normalize(rt);
        char *sbt = lrc_strip_parens(rt);
        char *nbt = lrc_normalize(sbt);
        free(sbt);
        bool tok = (nt && wtitle && strcmp(nt, wtitle) == 0) || (wbtitle && wbtitle[0] && nbt && strcmp(nbt, wbtitle) == 0);
        bool exact = (nt && wtitle && strcmp(nt, wtitle) == 0);
        free(nt); free(nbt);
        if (!tok) continue;

        bool aok = false;
        yyjson_val *singers = yyjson_obj_get(song, "singer");
        fw_buf joined; fw_buf_init(&joined);
        if (singers && yyjson_is_arr(singers)) {
            size_t si, sm; yyjson_val *sv;
            yyjson_arr_foreach(singers, si, sm, sv) {
                const char *sn = fw_json_str(sv, "name");
                if (sn) {
                    fw_buf_puts(&joined, sn);
                    char *ns = lrc_normalize(sn);
                    if (ns && ns[0] && wartist && (strstr(wartist, ns) || strstr(ns, wartist))) aok = true;
                    free(ns);
                }
            }
        } else if (singers && yyjson_is_str(singers)) {
            const char *ss = yyjson_get_str(singers);
            fw_buf_puts(&joined, ss);
        }
        char *nj = lrc_normalize(joined.data);
        fw_buf_free(&joined);
        if (!aok && nj && wartist && (strstr(nj, wartist) || strstr(wartist, nj))) aok = true;
        free(nj);
        if (!aok) continue;

        cands[nc] = song;
        exact_flag[nc] = exact ? 0 : 1;
        nc++;
    }
    free(wtitle); free(wbtitle); free(wartist);

    /* Exact matches first (stable up to 4) */
    size_t picked = 0;
    for (int pass = 0; pass < 2 && picked < 4; pass++) {
        for (size_t i = 0; i < nc && picked < 4; i++) {
            if (exact_flag[i] != pass) continue;
            picked++;
            yyjson_val *s = cands[i];
            const char *mid = fw_json_str(s, "mid"); if (!mid) mid = fw_json_str(s, "songmid");
            if (!mid || !mid[0]) continue;
            uint64_t sid = 0;
            bool has_sid = fw_json_u64(s, "id", &sid) || fw_json_u64(s, "songid", &sid);
            const char *stitle = fw_json_str(s, "name"); if (!stitle) stitle = fw_json_str(s, "songname");
            const char *salbum = fw_json_str(s, "albumname");

            /* FCG + musicu */
            const char *fks[11] = { "format","songmid","pcachetime","g_tk","loginUin","hostUin","inCharset","outCharset","notice","platform","needNewCode" };
            const char *fvs[11] = { "json", mid, "0", "5381", "0", "0", "utf8", "utf-8", "0", "yqq", "0" };
            char *fu = lrc_url_with_query("https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg", fks, fvs, 11, false);
            yyjson_doc *fcg_doc = NULL;
            fw_buf fbody; int fcode = 0;
            if (fu && lrc_http_get_text(ctx->client, fu, qq_hdr, 1, "qqmusic", 2*1024*1024, ctx->cancel_flag, &fbody, &fcode, NULL, 0) == FW_OK && fcode >= 200 && fcode < 300) {
                fcg_doc = parse_jsonp(fbody.data, fbody.len, "qqmusic", NULL, 0);
            }
            fw_buf_free(&fbody); free(fu);

            yyjson_mut_doc *mb = yyjson_mut_doc_new(NULL);
            yyjson_mut_val *mr = yyjson_mut_obj(mb); yyjson_mut_doc_set_root(mb, mr);
            yyjson_mut_val *mo = yyjson_mut_obj(mb);
            yyjson_mut_obj_add_strcpy(mb, mo, "module", "music.musichallSong.PlayLyricInfo");
            yyjson_mut_obj_add_strcpy(mb, mo, "method", "GetPlayLyricInfo");
            yyjson_mut_val *mp = yyjson_mut_obj(mb);
            yyjson_mut_obj_add_strcpy(mb, mp, "songMID", mid);
            yyjson_mut_obj_add_uint(mb, mp, "songID", has_sid ? sid : 0);
            yyjson_mut_obj_add_int(mb, mp, "crypt", 1); yyjson_mut_obj_add_int(mb, mp, "ct", 11); yyjson_mut_obj_add_int(mb, mp, "cv", 20090008);
            yyjson_mut_obj_add_int(mb, mp, "lrc_t", 0); yyjson_mut_obj_add_int(mb, mp, "qrc", 1); yyjson_mut_obj_add_int(mb, mp, "qrc_t", 0);
            yyjson_mut_obj_add_int(mb, mp, "roma", 1); yyjson_mut_obj_add_int(mb, mp, "roma_t", 0); yyjson_mut_obj_add_int(mb, mp, "trans", 1);
            yyjson_mut_obj_add_int(mb, mp, "trans_t", 0); yyjson_mut_obj_add_int(mb, mp, "type", 1);
            yyjson_mut_obj_add_val(mb, mo, "param", mp);
            yyjson_mut_obj_add_val(mb, mr, "music.musichallSong.PlayLyricInfo.GetPlayLyricInfo", mo);
            size_t mlen = 0; char *mjson = yyjson_mut_write(mb, 0, &mlen); yyjson_mut_doc_free(mb);

            yyjson_doc *mu_doc = NULL;
            if (mjson) {
                fw_http_response mresp;
                fw_http_request mreq = {0};
                mreq.method = "POST"; mreq.url = "https://u.y.qq.com/cgi-bin/musicu.fcg";
                mreq.headers = qq_hdr; mreq.header_count = 1;
                mreq.body = mjson; mreq.body_len = mlen; mreq.max_body = 2*1024*1024;
                mreq.cancel_flag = ctx->cancel_flag;
                if (fw_http_exec(ctx->client, &mreq, &mresp) == FW_OK && mresp.http_code >= 200 && mresp.http_code < 300) {
                    mu_doc = parse_jsonp(mresp.body.data, mresp.body.len, "qqmusic", NULL, 0);
                }
                fw_http_response_free(&mresp);
                free(mjson);
            }

            yyjson_val *mu_data = mu_doc ? yyjson_ptr_get(yyjson_doc_get_root(mu_doc), "/music.musichallSong.PlayLyricInfo.GetPlayLyricInfo/data") : NULL;
            char detail_url[160]; snprintf(detail_url, sizeof(detail_url), "https://y.qq.com/n/ryqq/songDetail/%s", mid);
            size_t cand_before = out->count;

            if (mu_data) {
                const char *qraw = fw_json_str(mu_data, "qrc");
                if (!qraw || !qraw[0]) qraw = fw_json_str(mu_data, "lyric");
                char *decoded_qrc = NULL;
                if (qraw && qq_decode_content(qraw, &decoded_qrc) && decoded_qrc) {
                    size_t b0 = out->count;
                    lrc_one("qqmusic", decoded_qrc, stitle ? stitle : q->title, q->artist, salbum ? salbum : q->album, out);
                    free(decoded_qrc);
                    if (out->count > b0) {
                        lrc_alt *a = &out->items[b0];
                        if (strcmp(a->sync_type, "richsync") == 0 || strcmp(a->sync_type, "wordsync") == 0) {
                            free(a->source_url); a->source_url = fw_strdup(detail_url);
                            lrc_alt_meta_set_str(a, "songmid", mid);
                            lrc_alt_meta_set_bool(a, "qrc", true);
                            if (has_sid) lrc_alt_meta_set_u64(a, "songid", sid);
                        } else {
                            lrc_alt_free(a); out->count = b0;
                        }
                    }
                }
            }

            yyjson_val *fcg_root = fcg_doc ? yyjson_doc_get_root(fcg_doc) : NULL;
            yyjson_val *payload = (fcg_root && fw_json_str(fcg_root, "lyric") && fw_json_str(fcg_root, "lyric")[0]) ? fcg_root : mu_data;
            if (payload) {
                static const char *FKS[3] = { "lyric", "trans", "roma" };
                static const char *PNS[3] = { "qqmusic", "qqmusic-translation", "qqmusic-romanization" };
                for (int fi = 0; fi < 3; fi++) {
                    if (fi == 0 && out->count > cand_before) continue;
                    const char *enc = fw_json_str(payload, FKS[fi]);
                    char *dec_txt = NULL;
                    if (enc && enc[0] && qq_decode_content(enc, &dec_txt) && dec_txt) {
                        size_t b0 = out->count;
                        lrc_one(PNS[fi], dec_txt, stitle ? stitle : q->title, q->artist, salbum ? salbum : q->album, out);
                        free(dec_txt);
                        for (size_t k = b0; k < out->count; k++) {
                            free(out->items[k].source_url); out->items[k].source_url = fw_strdup(detail_url);
                            lrc_alt_meta_set_str(&out->items[k], "songmid", mid);
                            if (has_sid) lrc_alt_meta_set_u64(&out->items[k], "songid", sid);
                        }
                    }
                }
            }

            if (out->count == cand_before) {
                char *amll = lrc_fetch_amll_ttml(ctx, "qq-lyrics", mid);
                if (amll) {
                    char *aurl = NULL;
                    char *emid = lrc_encode_path_seg(mid);
                    fw_buf ub; fw_buf_init(&ub);
                    fw_buf_printf(&ub, "https://raw.githubusercontent.com/amll-dev/amll-ttml-db/refs/heads/main/qq-lyrics/%s.ttml", emid ? emid : "");
                    aurl = fw_buf_take(&ub, NULL); free(emid);
                    size_t b0 = out->count;
                    lrc_one("qqmusic", amll, stitle ? stitle : q->title, q->artist, salbum ? salbum : q->album, out);
                    free(amll);
                    for (size_t k = b0; k < out->count; k++) {
                        free(out->items[k].source_url); out->items[k].source_url = fw_strdup(aurl);
                        lrc_alt_meta_set_str(&out->items[k], "songmid", mid);
                        lrc_alt_meta_set_str(&out->items[k], "aggregator", "amll-ttml-db");
                    }
                    free(aurl);
                }
            }
            if (fcg_doc) yyjson_doc_free(fcg_doc);
            if (mu_doc) yyjson_doc_free(mu_doc);
        }
    }

    yyjson_doc_free(sdoc);
    return FW_OK;
}
