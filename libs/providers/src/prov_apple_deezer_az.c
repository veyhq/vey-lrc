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

static bool prefix_match_str(const char *a, const char *b) {
    if (!a || !b || !a[0] || !b[0]) return false;
    return strcmp(a, b) == 0 || strncmp(a, b, strlen(b)) == 0 || strncmp(b, a, strlen(a)) == 0;
}

/* --------------------------------------------------------------- JWT helpers */
static yyjson_doc *jwt_part_doc(const char *tok, size_t part) {
    if (!tok) return NULL;
    const char *p = tok;
    for (size_t i = 0; i < part; i++) {
        p = strchr(p, '.');
        if (!p) return NULL;
        p++;
    }
    const char *end = strchr(p, '.');
    size_t len = end ? (size_t)(end - p) : strlen(p);
    if (len == 0) return NULL;
    fw_buf dec; fw_buf_init(&dec);
    if (!fw_base64_decode(&dec, p, len)) { fw_buf_free(&dec); return NULL; }
    yyjson_doc *d = yyjson_read(dec.data, dec.len, 0);
    fw_buf_free(&dec);
    return d;
}

static bool jwt_is_fresh(const char *tok, uint64_t *out_exp_ms) {
    yyjson_doc *d = jwt_part_doc(tok, 1);
    if (!d) return false;
    uint64_t exp_s = 0;
    bool ok = fw_json_u64(yyjson_doc_get_root(d), "exp", &exp_s);
    yyjson_doc_free(d);
    if (!ok) return false;
    uint64_t now_s = fw_unix_ms() / 1000ULL;
    if (exp_s <= now_s + 120ULL) return false;
    if (out_exp_ms) *out_exp_ms = fw_monotonic_ms() + (exp_s - now_s - 120ULL) * 1000ULL;
    return true;
}

static bool jwt_is_webplay_kid(const char *tok) {
    yyjson_doc *d = jwt_part_doc(tok, 0);
    if (!d) return false;
    const char *kid = fw_json_str(yyjson_doc_get_root(d), "kid");
    bool res = kid && strcmp(kid, "WebPlayKid") == 0;
    yyjson_doc_free(d);
    return res;
}

static bool is_jwt_char(char c) {
    return isalnum((unsigned char)c) || c == '-' || c == '_';
}

/* --------------------------------------------------------------- Apple Music */
static const char *APPLE_WEB_UA = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

static fw_mutex g_apple_mu;
static int      g_apple_mu_init = 0;
static char    *g_apple_tok = NULL;
static uint64_t g_apple_exp_ms = 0;
static uint64_t g_apple_fail_until = 0;

static void apple_lock(void) {
    if (!g_apple_mu_init) { fw_mutex_init(&g_apple_mu); g_apple_mu_init = 1; }
    fw_mutex_lock(&g_apple_mu);
}

static char *apple_get_web_token(lrc_http_ctx *ctx) {
    apple_lock();
    uint64_t now = fw_monotonic_ms();
    if (g_apple_tok && g_apple_exp_ms > now) {
        char *ret = fw_strdup(g_apple_tok);
        fw_mutex_unlock(&g_apple_mu);
        return ret;
    }
    if (g_apple_fail_until > now) {
        fw_mutex_unlock(&g_apple_mu);
        return NULL;
    }
    fw_mutex_unlock(&g_apple_mu);

    fw_buf html; int code = 0;
    char *found_tok = NULL; uint64_t found_exp = 0;
    if (lrc_http_get_text(ctx->client, "https://music.apple.com/", NULL, 0, "apple music", 4*1024*1024, ctx->cancel_flag, &html, &code, NULL, 0) == FW_OK &&
        code >= 200 && code < 300 && html.data) {
        const char *idx_js = strstr(html.data, "/assets/index");
        if (idx_js) {
            const char *end = idx_js;
            while (*end && !isspace((unsigned char)*end) && *end != '"' && *end != '\'') end++;
            if (end > idx_js + 3 && memcmp(end - 3, ".js", 3) == 0) {
                char *spath = fw_strndup(idx_js, (size_t)(end - idx_js));
                fw_buf js_url; fw_buf_init(&js_url);
                fw_buf_printf(&js_url, "https://music.apple.com%s", spath ? spath : "");
                free(spath);
                fw_buf js; int jcode = 0;
                if (lrc_http_get_text(ctx->client, js_url.data, NULL, 0, "apple music", 8*1024*1024, ctx->cancel_flag, &js, &jcode, NULL, 0) == FW_OK &&
                    jcode >= 200 && jcode < 300 && js.data) {
                    char *fallback = NULL; uint64_t fb_exp = 0;
                    for (size_t i = 0; i + 16 < js.len; i++) {
                        if (memcmp(js.data + i, "eyJ", 3) != 0) continue;
                        size_t p1 = i;
                        while (p1 < js.len && is_jwt_char(js.data[p1])) p1++;
                        if (p1 - i < 13 || p1 >= js.len || js.data[p1] != '.') continue;
                        size_t s2 = p1 + 1;
                        if (s2 + 3 >= js.len || memcmp(js.data + s2, "eyJ", 3) != 0) continue;
                        size_t p2 = s2;
                        while (p2 < js.len && is_jwt_char(js.data[p2])) p2++;
                        if (p2 - s2 < 13 || p2 >= js.len || js.data[p2] != '.') continue;
                        size_t s3 = p2 + 1;
                        size_t p3 = s3;
                        while (p3 < js.len && is_jwt_char(js.data[p3])) p3++;
                        if (p3 - s3 < 10) continue;

                        char *cand = fw_strndup(js.data + i, p3 - i);
                        uint64_t cexp = 0;
                        bool fresh = jwt_is_fresh(cand, &cexp);
                        if (jwt_is_webplay_kid(cand)) {
                            if (fresh) { found_tok = cand; found_exp = cexp; break; }
                            if (!fallback) { fallback = cand; fb_exp = cexp; } else free(cand);
                        } else if (!fallback && fresh) {
                            fallback = cand; fb_exp = cexp;
                        } else {
                            free(cand);
                        }
                        i = p3;
                    }
                    if (!found_tok && fallback) { found_tok = fallback; found_exp = fb_exp; }
                    else free(fallback);
                }
                fw_buf_free(&js);
                fw_buf_free(&js_url);
            }
        }
    }
    fw_buf_free(&html);

    apple_lock();
    if (found_tok) {
        free(g_apple_tok);
        g_apple_tok = fw_strdup(found_tok);
        g_apple_exp_ms = found_exp ? found_exp : (fw_monotonic_ms() + 3600000ULL);
        g_apple_fail_until = 0;
    } else {
        g_apple_fail_until = fw_monotonic_ms() + 30000ULL;
    }
    fw_mutex_unlock(&g_apple_mu);
    return found_tok;
}

static fw_status apple_get_json(lrc_http_ctx *ctx, const char *tok, const char *url, const char *user_tok, yyjson_doc **out_doc, bool *nf) {
    fw_buf auth; fw_buf_init(&auth); fw_buf_printf(&auth, "Bearer %s", tok);
    fw_http_header hdrs[8] = {
        { "Authorization", auth.data },
        { "User-Agent", APPLE_WEB_UA },
        { "Accept", "application/json" },
        { "Accept-Language", "en-US,en;q=0.9" },
        { "Origin", "https://music.apple.com" },
        { "Referer", "https://music.apple.com/" }
    };
    size_t nh = 6;
    if (user_tok && user_tok[0]) {
        hdrs[nh++] = (fw_http_header){ "music-user-token", user_tok };
        hdrs[nh++] = (fw_http_header){ "media-user-token", user_tok };
    }
    fw_status st = lrc_http_get_json(ctx->client, url, hdrs, nh, "apple music", ctx->cancel_flag, out_doc, nf, NULL, 0);
    fw_buf_free(&auth);
    return st;
}

static bool apple_song_has_lyrics(yyjson_val *song) {
    yyjson_val *hl = yyjson_ptr_get(song, "/attributes/hasLyrics");
    if (!hl || !yyjson_is_bool(hl)) return true;
    return yyjson_get_bool(hl);
}

static char *apple_extract_ttml(yyjson_val *root) {
    yyjson_val *attrs = yyjson_ptr_get(root, "/data/0/attributes");
    if (!attrs) return NULL;
    const char *t = fw_json_str(attrs, "ttml");
    if (!non_ws(t)) t = fw_json_str(attrs, "ttmlLocalizations");
    if (t && strstr(t, "<tt")) return fw_strdup(t);
    return NULL;
}

fw_status lrc_fetch_apple_music(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap) {
    (void)err; (void)err_cap;
    if (!ctx || !q || !out) return FW_ERR_INVALID;
    bool has_id = non_ws(q->apple_music_id) || lrc_valid_isrc(q->isrc) || (non_ws(q->title) && non_ws(q->artist));
    if (!has_id) return FW_OK;

    const char *utok_env = getenv("VEY_APPLE_MUSIC_USER_TOKEN");
    char *utok = (utok_env && non_ws(utok_env)) ? fw_strdup(utok_env) : NULL;
    if (utok) fw_trim_inplace(utok);

    char *wtok = apple_get_web_token(ctx);
    yyjson_doc *song_doc = NULL;
    yyjson_val *song = NULL;

    if (wtok) {
        if (non_ws(q->apple_music_id)) {
            char u[256];
            snprintf(u, sizeof(u), "https://amp-api.music.apple.com/v1/catalog/us/songs/%s", q->apple_music_id);
            yyjson_doc *d = NULL; bool nf = false;
            if (apple_get_json(ctx, wtok, u, utok, &d, &nf) == FW_OK && d) {
                yyjson_val *first = yyjson_arr_get_first(yyjson_obj_get(yyjson_doc_get_root(d), "data"));
                if (first) { song_doc = d; song = first; }
                else yyjson_doc_free(d);
            }
        }
        if ((!song || !apple_song_has_lyrics(song)) && lrc_valid_isrc(q->isrc)) {
            char u[256];
            snprintf(u, sizeof(u), "https://amp-api.music.apple.com/v1/catalog/us/songs?filter[isrc]=%s", q->isrc);
            yyjson_doc *d = NULL; bool nf = false;
            if (apple_get_json(ctx, wtok, u, utok, &d, &nf) == FW_OK && d) {
                yyjson_val *arr = yyjson_obj_get(yyjson_doc_get_root(d), "data");
                yyjson_val *pick = NULL;
                if (arr && yyjson_is_arr(arr)) {
                    size_t idx, max; yyjson_val *s;
                    yyjson_arr_foreach(arr, idx, max, s) {
                        if (!pick) pick = s;
                        if (apple_song_has_lyrics(s)) { pick = s; break; }
                    }
                }
                if (pick && (!song || apple_song_has_lyrics(pick))) {
                    if (song_doc) yyjson_doc_free(song_doc);
                    song_doc = d; song = pick;
                } else {
                    yyjson_doc_free(d);
                }
            }
        }
        if ((!song || !apple_song_has_lyrics(song)) && non_ws(q->title) && non_ws(q->artist)) {
            char *it_q = lrc_identity_title(q->title);
            char *wt = lrc_normalize_folded(it_q); free(it_q);
            char *wa = lrc_normalize_folded(q->artist);
            size_t pal = 0; const char *pap = lrc_primary_artist(q->artist, &pal);
            char *pa_str = fw_strndup(pap, pal);
            char *pa = lrc_normalize_folded(pa_str);

            fw_buf t1, t2, t3; fw_buf_init(&t1); fw_buf_init(&t2); fw_buf_init(&t3);
            fw_buf_printf(&t1, "%s %s", q->title, q->artist);
            fw_buf_printf(&t2, "%s %s", q->artist, q->title);
            fw_buf_printf(&t3, "%s %s", q->title, pa_str ? pa_str : "");
            const char *terms[3] = { fw_trim_inplace(t1.data), fw_trim_inplace(t2.data), fw_trim_inplace(t3.data) };

            for (int ti = 0; ti < 3; ti++) {
                if (!terms[ti][0]) continue;
                const char *ks[3] = { "types", "limit", "term" };
                const char *vs[3] = { "songs", "25", terms[ti] };
                char *u = lrc_url_with_query("https://amp-api.music.apple.com/v1/catalog/us/search", ks, vs, 3, true);
                yyjson_doc *d = NULL; bool nf = false;
                if (u && apple_get_json(ctx, wtok, u, utok, &d, &nf) == FW_OK && d) {
                    yyjson_val *arr = yyjson_ptr_get(yyjson_doc_get_root(d), "/results/songs/data");
                    yyjson_val *best = NULL; uint8_t best_nl = 2; uint64_t best_diff = UINT64_MAX;
                    if (arr && yyjson_is_arr(arr)) {
                        size_t idx, max; yyjson_val *s;
                        yyjson_arr_foreach(arr, idx, max, s) {
                            yyjson_val *at = yyjson_obj_get(s, "attributes");
                            char *itn = lrc_identity_title(fw_json_str(at, "name"));
                            char *ntn = lrc_normalize_folded(itn); free(itn);
                            bool tok = wt && wt[0] && ntn && strcmp(ntn, wt) == 0;
                            free(ntn);
                            if (!tok) continue;
                            char *nan = lrc_normalize_folded(fw_json_str(at, "artistName"));
                            bool aok = nan && (prefix_match_str(nan, wa) || prefix_match_str(nan, pa));
                            free(nan);
                            if (!aok) continue;
                            uint8_t nl = apple_song_has_lyrics(s) ? 0 : 1;
                            double ms = 0.0; uint64_t diff = 0;
                            if (q->has_duration_ms && fw_json_f64(at, "durationInMillis", &ms)) {
                                diff = (uint64_t)(fabs(ms - (double)q->duration_ms) / 1000.0);
                            }
                            if (!best || nl < best_nl || (nl == best_nl && diff < best_diff)) {
                                best = s; best_nl = nl; best_diff = diff;
                            }
                        }
                    }
                    if (best && (!song || !apple_song_has_lyrics(song))) {
                        if (song_doc) yyjson_doc_free(song_doc);
                        song_doc = d; song = best;
                        if (apple_song_has_lyrics(song)) { free(u); break; }
                    } else {
                        yyjson_doc_free(d);
                    }
                }
                free(u);
            }
            fw_buf_free(&t1); fw_buf_free(&t2); fw_buf_free(&t3);
            free(wt); free(wa); free(pa_str); free(pa);
        }
    }

    const char *song_id = song ? fw_json_str(song, "id") : NULL;
    if ((!song_id || !song_id[0]) && non_ws(q->apple_music_id)) song_id = q->apple_music_id;

    char *ttml = NULL;
    char *src_url = NULL;
    const char *aggregator = NULL;
    if (song_id && song_id[0]) {
        if (utok && wtok) {
            static const char *EPS[2] = { "syllable-lyrics", "lyrics" };
            for (int ei = 0; ei < 2 && !ttml; ei++) {
                char base[256];
                snprintf(base, sizeof(base), "https://amp-api.music.apple.com/v1/catalog/us/songs/%s/%s?l%%5Blyrics%%5D=en-US&extend=ttmlLocalizations&l%%5Bscript%%5D=en-Latn", song_id, EPS[ei]);
                yyjson_doc *ld = NULL; bool nf = false;
                if (apple_get_json(ctx, wtok, base, utok, &ld, &nf) == FW_OK && ld) {
                    ttml = apple_extract_ttml(yyjson_doc_get_root(ld));
                    yyjson_doc_free(ld);
                }
            }
            if (ttml) {
                const char *u = song ? fw_json_str(yyjson_obj_get(song, "attributes"), "url") : NULL;
                if (u && u[0]) src_url = fw_strdup(u);
                else {
                    char sb[128]; snprintf(sb, sizeof(sb), "https://music.apple.com/us/song/%s", song_id);
                    src_url = fw_strdup(sb);
                }
            }
        }
        if (!ttml) {
            ttml = lrc_fetch_amll_ttml(ctx, "am-lyrics", song_id);
            if (ttml) {
                aggregator = "amll-ttml-db";
                char *es = lrc_encode_path_seg(song_id);
                fw_buf sb; fw_buf_init(&sb);
                fw_buf_printf(&sb, "https://raw.githubusercontent.com/amll-dev/amll-ttml-db/refs/heads/main/am-lyrics/%s.ttml", es ? es : "");
                src_url = fw_buf_take(&sb, NULL);
                free(es);
            }
        }
    }

    if (ttml) {
        yyjson_val *at = song ? yyjson_obj_get(song, "attributes") : NULL;
        const char *t = at ? fw_json_str(at, "name") : NULL;       if (!t) t = q->title;
        const char *a = at ? fw_json_str(at, "artistName") : NULL; if (!a) a = q->artist;
        const char *al = at ? fw_json_str(at, "albumName") : NULL; if (!al) al = q->album;
        size_t before = out->count;
        lrc_one("apple music", ttml, t, a, al, out);
        for (size_t i = before; i < out->count; i++) {
            lrc_alt *alt = &out->items[i];
            if (src_url) { free(alt->source_url); alt->source_url = fw_strdup(src_url); }
            lrc_alt_meta_set_str(alt, "apple_music_id", song_id);
            if (aggregator) lrc_alt_meta_set_str(alt, "aggregator", aggregator);
            const char *isrc = at ? fw_json_str(at, "isrc") : NULL;
            if (!lrc_valid_isrc(isrc)) isrc = lrc_valid_isrc(q->isrc) ? q->isrc : NULL;
            if (isrc) lrc_alt_meta_set_str(alt, "isrc", isrc);
            uint64_t dur = 0;
            if (at && fw_json_u64(at, "durationInMillis", &dur)) lrc_alt_meta_set_u64(alt, "duration_ms", dur);
        }
    }

    free(ttml); free(src_url); free(wtok); free(utok);
    if (song_doc) yyjson_doc_free(song_doc);
    return FW_OK;
}

/* --------------------------------------------------------------- Deezer */
static const char *DEEZER_UA = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/144.0.0.0 Safari/537.36";
static const char *DEEZER_GQL =
    "query GetLyrics($trackId: String!) { track(trackId: $trackId) { id lyrics { id text "
    "...SynchronizedWordByWordLines ...SynchronizedLines licence copyright writers __typename } __typename } } "
    "fragment SynchronizedWordByWordLines on Lyrics { id synchronizedWordByWordLines { start end words { start end word __typename } __typename } __typename } "
    "fragment SynchronizedLines on Lyrics { id synchronizedLines { lrcTimestamp line lineTranslated milliseconds duration __typename } __typename }";

static fw_mutex g_dz_mu;
static int      g_dz_mu_init = 0;
static char    *g_dz_jwt = NULL;
static uint64_t g_dz_exp_ms = 0;
static uint64_t g_dz_fail_until = 0;

static char *deezer_env_cookie(void) {
    const char *raw = getenv("VEY_DEEZER_ARL");
    if (!raw || !non_ws(raw)) return NULL;
    char *copy = fw_strdup(raw);
    char *tr = fw_trim_inplace(copy);
    char *res = NULL;
    if (strncmp(tr, "refresh-token=", 14) == 0) {
        char *t = fw_trim_inplace(tr + 14);
        if (t[0]) { fw_buf b; fw_buf_init(&b); fw_buf_printf(&b, "refresh-token=%s", t); res = fw_buf_take(&b, NULL); }
    } else {
        if (strncmp(tr, "arl=", 4) == 0) tr = fw_trim_inplace(tr + 4);
        if (tr[0]) { fw_buf b; fw_buf_init(&b); fw_buf_printf(&b, "arl=%s", tr); res = fw_buf_take(&b, NULL); }
    }
    free(copy);
    return res;
}

static char *deezer_get_jwt(lrc_http_ctx *ctx, const char *cookie) {
    if (!g_dz_mu_init) { fw_mutex_init(&g_dz_mu); g_dz_mu_init = 1; }
    fw_mutex_lock(&g_dz_mu);
    uint64_t now = fw_monotonic_ms();
    if (g_dz_jwt && g_dz_exp_ms > now) {
        char *r = fw_strdup(g_dz_jwt);
        fw_mutex_unlock(&g_dz_mu);
        return r;
    }
    if (g_dz_fail_until > now) {
        fw_mutex_unlock(&g_dz_mu);
        return NULL;
    }
    fw_mutex_unlock(&g_dz_mu);

    fw_http_header hdrs[4] = {
        { "User-Agent", DEEZER_UA },
        { "Content-Type", "application/json" },
        { "Accept", "*/*" },
        { "Cookie", cookie }
    };
    yyjson_doc *doc = NULL; bool nf = false;
    char *jwt = NULL;
    if (lrc_http_post_json(ctx->client, "https://auth.deezer.com/login/renew?jo=p&rto=c&i=c", hdrs, 4, "{}", 2, "deezer", ctx->cancel_flag, &doc, &nf, NULL, 0) == FW_OK && doc) {
        const char *j = fw_json_str(yyjson_doc_get_root(doc), "jwt");
        if (j && j[0]) jwt = fw_strdup(j);
        yyjson_doc_free(doc);
    }

    fw_mutex_lock(&g_dz_mu);
    if (jwt) {
        free(g_dz_jwt);
        g_dz_jwt = fw_strdup(jwt);
        uint64_t exp = 0;
        g_dz_exp_ms = jwt_is_fresh(jwt, &exp) ? exp : (fw_monotonic_ms() + 3000000ULL);
        g_dz_fail_until = 0;
    } else {
        g_dz_fail_until = fw_monotonic_ms() + 20000ULL;
    }
    fw_mutex_unlock(&g_dz_mu);
    return jwt;
}

fw_status lrc_fetch_deezer(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap) {
    if (!ctx || !q || !out) return FW_ERR_INVALID;
    char *cookie = deezer_env_cookie();
    if (!cookie) return FW_OK;
    if (!non_ws(q->title) || !non_ws(q->artist)) { free(cookie); return FW_OK; }

    char *jwt = deezer_get_jwt(ctx, cookie);
    free(cookie);
    if (!jwt) return FW_OK;

    fw_buf term; fw_buf_init(&term);
    fw_buf_printf(&term, "%s %s", q->title, q->artist);
    const char *ks[2] = { "q", "limit" }; const char *vs[2] = { term.data, "10" };
    char *surl = lrc_url_with_query("https://api.deezer.com/search/track", ks, vs, 2, false);
    fw_buf_free(&term);

    yyjson_doc *sdoc = NULL; bool nf = false;
    fw_status st = lrc_http_get_json(ctx->client, surl, NULL, 0, "deezer", ctx->cancel_flag, &sdoc, &nf, err, err_cap);
    free(surl);
    if (st != FW_OK || !sdoc) { free(jwt); return st; }

    char *it_q = lrc_identity_title(q->title);
    char *wt = lrc_normalize_folded(it_q); free(it_q);
    char *wa = lrc_normalize_folded(q->artist);
    size_t pal = 0; const char *pap = lrc_primary_artist(q->artist, &pal);
    char *pa_str = fw_strndup(pap, pal);
    char *pa = lrc_normalize_folded(pa_str);
    free(pa_str);

    yyjson_val *best = NULL; uint64_t best_diff = UINT64_MAX;
    yyjson_val *arr = yyjson_obj_get(yyjson_doc_get_root(sdoc), "data");
    if (arr && yyjson_is_arr(arr)) {
        size_t idx, max; yyjson_val *tr;
        yyjson_arr_foreach(arr, idx, max, tr) {
            char *itn = lrc_identity_title(fw_json_str(tr, "title"));
            char *nt = lrc_normalize_folded(itn); free(itn);
            bool tok = wt && wt[0] && nt && strcmp(nt, wt) == 0;
            free(nt);
            if (!tok) continue;
            char *na = lrc_normalize_folded(fw_json_str(yyjson_obj_get(tr, "artist"), "name"));
            bool aok = na && (prefix_match_str(na, wa) || prefix_match_str(na, pa));
            free(na);
            if (!aok) continue;
            double secs = 0.0; uint64_t diff = 0;
            if (q->has_duration_ms && fw_json_f64(tr, "duration", &secs)) {
                diff = (uint64_t)fabs(secs - (double)q->duration_ms / 1000.0);
            }
            if (!best || diff < best_diff) { best = tr; best_diff = diff; }
        }
    }
    free(wt); free(wa); free(pa);

    if (!best) { free(jwt); yyjson_doc_free(sdoc); return FW_OK; }

    char tid[64] = {0};
    uint64_t tid_n = 0;
    const char *tid_s = fw_json_str(best, "id");
    if (fw_json_u64(best, "id", &tid_n)) snprintf(tid, sizeof(tid), "%llu", (unsigned long long)tid_n);
    else if (tid_s) snprintf(tid, sizeof(tid), "%s", tid_s);
    if (!tid[0]) { free(jwt); yyjson_doc_free(sdoc); return FW_OK; }

    yyjson_mut_doc *pb = yyjson_mut_doc_new(NULL);
    yyjson_mut_val *pr = yyjson_mut_obj(pb); yyjson_mut_doc_set_root(pb, pr);
    yyjson_mut_obj_add_strcpy(pb, pr, "operationName", "GetLyrics");
    yyjson_mut_val *vars = yyjson_mut_obj(pb);
    yyjson_mut_obj_add_strcpy(pb, vars, "trackId", tid);
    yyjson_mut_obj_add_val(pb, pr, "variables", vars);
    yyjson_mut_obj_add_strcpy(pb, pr, "query", DEEZER_GQL);
    size_t plen = 0; char *pjson = yyjson_mut_write(pb, 0, &plen);
    yyjson_mut_doc_free(pb);

    fw_buf auth; fw_buf_init(&auth); fw_buf_printf(&auth, "Bearer %s", jwt);
    fw_http_header ghdrs[4] = {
        { "Authorization", auth.data },
        { "Content-Type", "application/json" },
        { "Accept", "*/*" },
        { "User-Agent", DEEZER_UA }
    };
    yyjson_doc *gdoc = NULL;
    st = lrc_http_post_json(ctx->client, "https://pipe.deezer.com/api", ghdrs, 4, pjson, plen, "deezer", ctx->cancel_flag, &gdoc, &nf, err, err_cap);
    fw_buf_free(&auth); free(pjson); free(jwt);
    if (st != FW_OK || !gdoc) { yyjson_doc_free(sdoc); return st; }

    yyjson_val *groot = yyjson_doc_get_root(gdoc);
    yyjson_val *e0 = yyjson_arr_get_first(yyjson_obj_get(groot, "errors"));
    if (e0) {
        const char *msg = fw_json_str(e0, "message");
        if (msg && (fw_strcasestr(msg, "token") || fw_strcasestr(msg, "unauthorized"))) {
            fw_mutex_lock(&g_dz_mu);
            free(g_dz_jwt); g_dz_jwt = NULL; g_dz_exp_ms = 0;
            fw_mutex_unlock(&g_dz_mu);
            yyjson_doc_free(gdoc); yyjson_doc_free(sdoc);
            return FW_OK;
        }
        if (err && err_cap) snprintf(err, err_cap, "%s", msg ? msg : "graphql error");
        yyjson_doc_free(gdoc); yyjson_doc_free(sdoc);
        return FW_ERR_HTTP;
    }

    yyjson_val *lyr = yyjson_ptr_get(groot, "/data/track/lyrics");
    if (lyr && yyjson_is_obj(lyr)) {
        lrc_parsed parsed; lrc_parsed_init(&parsed);
        const char *tt = fw_json_str(best, "title"); if (!tt) tt = q->title;
        const char *ta = fw_json_str(yyjson_obj_get(best, "artist"), "name"); if (!ta) ta = q->artist;
        const char *tal = fw_json_str(yyjson_obj_get(best, "album"), "title"); if (!tal) tal = q->album;
        parsed.title = tt ? fw_strdup(tt) : NULL;
        parsed.artist = ta ? fw_strdup(ta) : NULL;
        parsed.album = tal ? fw_strdup(tal) : NULL;

        const char *sync_type = "plain";
        yyjson_val *wl = yyjson_obj_get(lyr, "synchronizedWordByWordLines");
        if (wl && yyjson_is_arr(wl) && yyjson_arr_size(wl) > 0) {
            size_t li, lm; yyjson_val *line;
            yyjson_arr_foreach(wl, li, lm, line) {
                lrc_line l = {0};
                double s = 0, e = 0;
                if (fw_json_f64(line, "start", &s)) { l.has_start_ms = true; l.start_ms = (uint64_t)llround(s); }
                if (fw_json_f64(line, "end", &e))   { l.has_end_ms = true;   l.end_ms = (uint64_t)llround(e); }
                yyjson_val *ws = yyjson_obj_get(line, "words");
                fw_buf ltxt; fw_buf_init(&ltxt);
                if (ws && yyjson_is_arr(ws)) {
                    size_t wi, wm; yyjson_val *w;
                    yyjson_arr_foreach(ws, wi, wm, w) {
                        const char *wt2 = fw_json_str(w, "word");
                        if (!wt2) continue;
                        fw_buf wb; fw_buf_init(&wb); fw_buf_puts(&wb, wt2);
                        if (wi + 1 < wm) fw_buf_putc(&wb, ' ');
                        fw_buf_puts(&ltxt, wb.data);
                        lrc_word *nw = (lrc_word *)realloc(l.words, (l.word_count + 1) * sizeof(lrc_word));
                        if (nw) {
                            l.words = nw;
                            lrc_word *dw = &nw[l.word_count++];
                            memset(dw, 0, sizeof(*dw));
                            double ws_ms = 0, we_ms = 0;
                            if (fw_json_f64(w, "start", &ws_ms)) dw->start_ms = (uint64_t)llround(ws_ms);
                            if (fw_json_f64(w, "end", &we_ms)) { dw->has_end_ms = true; dw->end_ms = (uint64_t)llround(we_ms); }
                            dw->text = fw_buf_take(&wb, NULL);
                        } else fw_buf_free(&wb);
                    }
                }
                char *chk = fw_strdup(ltxt.data ? ltxt.data : "");
                if (chk && non_ws(chk)) {
                    l.text = fw_buf_take(&ltxt, NULL);
                    lrc_line *nl = (lrc_line *)realloc(parsed.lines, (parsed.line_count + 1) * sizeof(lrc_line));
                    if (nl) { parsed.lines = nl; nl[parsed.line_count++] = l; }
                    else lrc_line_free(&l);
                } else {
                    fw_buf_free(&ltxt); lrc_line_free(&l);
                }
                free(chk);
            }
            if (parsed.line_count > 0) sync_type = "wordsync";
        }
        if (parsed.line_count == 0) {
            yyjson_val *sl = yyjson_obj_get(lyr, "synchronizedLines");
            if (sl && yyjson_is_arr(sl)) {
                size_t li, lm; yyjson_val *line;
                yyjson_arr_foreach(sl, li, lm, line) {
                    const char *t = fw_json_str(line, "line");
                    if (!t || !non_ws(t)) continue;
                    char *tc = fw_strdup(t); fw_trim_inplace(tc);
                    lrc_line l = {0}; l.text = tc;
                    double ms = 0, dur = 0;
                    if (fw_json_f64(line, "milliseconds", &ms)) {
                        l.has_start_ms = true; l.start_ms = (uint64_t)llround(ms);
                        if (fw_json_f64(line, "duration", &dur)) {
                            l.has_end_ms = true; l.end_ms = l.start_ms + (uint64_t)llround(dur);
                        }
                    }
                    lrc_line *nl = (lrc_line *)realloc(parsed.lines, (parsed.line_count + 1) * sizeof(lrc_line));
                    if (nl) { parsed.lines = nl; nl[parsed.line_count++] = l; } else lrc_line_free(&l);
                }
                if (parsed.line_count > 0) sync_type = "synced";
            }
        }
        if (parsed.line_count == 0) {
            const char *txt = fw_json_str(lyr, "text");
            if (txt && non_ws(txt)) {
                lrc_parse_result pres;
                if (lrc_parse_any(txt, strlen(txt), &pres) == FW_OK) {
                    for (size_t i = 0; i < pres.ttml_info.parsed.line_count; i++) {
                        lrc_line *nl = (lrc_line *)realloc(parsed.lines, (parsed.line_count + 1) * sizeof(lrc_line));
                        if (nl) {
                            parsed.lines = nl;
                            nl[parsed.line_count++] = pres.ttml_info.parsed.lines[i];
                            memset(&pres.ttml_info.parsed.lines[i], 0, sizeof(lrc_line));
                        }
                    }
                    lrc_parse_result_free(&pres);
                }
                sync_type = "plain";
            }
        }
        if (parsed.line_count > 0) {
            lrc_alt alt = {0};
            alt.provider = fw_strdup("deezer");
            const char *link = fw_json_str(best, "link");
            if (link && link[0]) alt.source_url = fw_strdup(link);
            else { char db[96]; snprintf(db, sizeof(db), "https://www.deezer.com/track/%s", tid); alt.source_url = fw_strdup(db); }
            alt.attribution = fw_strdup("deezer");
            alt.license = fw_strdup(lrc_license_for("deezer"));
            alt.sync_type = fw_strdup(sync_type);
            alt.format = fw_strdup("ttml");
            lrc_ttml_to_xml(&parsed, sync_type, "deezer-graphql", &alt.ttml, NULL);
            alt.raw = yyjson_val_write(lyr, 0, NULL);
            alt.has_lyrics = true; alt.lyrics = parsed;
            lrc_alt_meta_set_str(&alt, "deezer_id", tid);
            const char *isrc = fw_json_str(best, "isrc");
            if (lrc_valid_isrc(isrc)) lrc_alt_meta_set_str(&alt, "isrc", isrc);
            const char *cp = fw_json_str(lyr, "copyright");
            if (cp && cp[0]) lrc_alt_meta_set_str(&alt, "copyright", cp);
            alt.priority = lrc_compute_priority(&alt);
            lrc_alt_list_push(out, &alt);
        } else {
            lrc_parsed_free(&parsed);
        }
    }

    yyjson_doc_free(gdoc);
    yyjson_doc_free(sdoc);
    return FW_OK;
}

/* --------------------------------------------------------------- AZLyrics (last resort) */
fw_status lrc_fetch_azlyrics(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap) {
    if (!ctx || !q || !out) return FW_ERR_INVALID;
    if (!non_ws(q->title) || !non_ws(q->artist)) {
        if (err && err_cap) snprintf(err, err_cap, "title and artist are required");
        return FW_ERR_INVALID;
    }
    if (strlen(q->title) > 256 || strlen(q->artist) > 256) {
        if (err && err_cap) snprintf(err, err_cap, "query fields must be 256 bytes or fewer");
        return FW_ERR_INVALID;
    }
    fw_buf qb; fw_buf_init(&qb); fw_buf_printf(&qb, "%s %s", q->title, q->artist);
    const char *ks[1] = { "q" }; const char *vs[1] = { qb.data };
    char *surl = lrc_url_with_query("https://www.azlyrics.com/search/", ks, vs, 1, true);
    fw_buf_free(&qb);

    fw_buf shtml; int code = 0;
    fw_status st = lrc_http_get_text(ctx->client, surl, NULL, 0, "azlyrics", 2*1024*1024, ctx->cancel_flag, &shtml, &code, err, err_cap);
    free(surl);
    if (st != FW_OK) { fw_buf_free(&shtml); return st; }
    if (code < 200 || code >= 300) {
        fw_buf_free(&shtml);
        if (err && err_cap) snprintf(err, err_cap, "AZLyrics HTTP %d", code);
        return FW_ERR_HTTP;
    }

    const char *hit = shtml.data ? strstr(shtml.data, "/lyrics/") : NULL;
    char path[512] = {0};
    while (hit) {
        const char *q1 = hit - 1;
        /* Ensure preceded by href="..." or https://www.azlyrics.com */
        const char *end = hit;
        while (*end && *end != '"' && *end != '\'' && !isspace((unsigned char)*end)) end++;
        if (end > hit + 5 && memcmp(end - 5, ".html", 5) == 0 && (size_t)(end - hit) < sizeof(path)) {
            (void)q1;
            memcpy(path, hit, (size_t)(end - hit));
            path[end - hit] = '\0';
            break;
        }
        hit = strstr(hit + 8, "/lyrics/");
    }
    fw_buf_free(&shtml);
    if (!path[0]) return FW_OK;

    char page_url[600];
    snprintf(page_url, sizeof(page_url), "https://www.azlyrics.com%s", path);
    fw_buf page; int pcode = 0;
    st = lrc_http_get_text(ctx->client, page_url, NULL, 0, "azlyrics", 2*1024*1024, ctx->cancel_flag, &page, &pcode, err, err_cap);
    if (st != FW_OK || pcode < 200 || pcode >= 300 || !page.data) { fw_buf_free(&page); return st; }

    if (strstr(page.data, "request for access") || strstr(page.data, "az_unblock")) {
        fw_buf_free(&page);
        if (err && err_cap) snprintf(err, err_cap, "AZLyrics blocked automated access");
        return FW_ERR_HTTP;
    }

    const char *marker = strstr(page.data, "<!-- Usage of azlyrics.com content");
    if (!marker) { fw_buf_free(&page); return FW_OK; }
    const char *cend = strstr(marker, "-->");
    if (!cend) { fw_buf_free(&page); return FW_OK; }
    const char *block = cend + 3;
    const char *next_cmt = strstr(block, "<!--");
    size_t blen = next_cmt ? (size_t)(next_cmt - block) : strlen(block);

    /* Strip tags -> '\n', decode HTML, collapse blank lines */
    fw_buf stripped; fw_buf_init(&stripped);
    bool in_tag = false;
    for (size_t i = 0; i < blen; i++) {
        if (block[i] == '<') { in_tag = true; fw_buf_putc(&stripped, '\n'); }
        else if (block[i] == '>') { in_tag = false; }
        else if (!in_tag) fw_buf_putc(&stripped, block[i]);
    }
    fw_buf dec; fw_buf_init(&dec);
    fw_html_decode(&dec, stripped.data ? stripped.data : "", stripped.len);
    fw_buf_free(&stripped);
    fw_buf_free(&page);

    fw_buf raw; fw_buf_init(&raw);
    size_t i = 0;
    while (i < dec.len) {
        size_t ls = i;
        while (i < dec.len && dec.data[i] != '\n' && dec.data[i] != '\r') i++;
        size_t le = i;
        if (i < dec.len && dec.data[i] == '\r') i++;
        if (i < dec.len && dec.data[i] == '\n') i++;
        while (ls < le && isspace((unsigned char)dec.data[ls])) ls++;
        while (le > ls && isspace((unsigned char)dec.data[le - 1])) le--;
        if (le > ls) {
            if (raw.len > 0) fw_buf_putc(&raw, '\n');
            fw_buf_append(&raw, dec.data + ls, le - ls);
        }
    }
    fw_buf_free(&dec);

    if (raw.len > 0) {
        size_t before = out->count;
        lrc_one("azlyrics", raw.data, q->title, q->artist, q->album, out);
        for (size_t k = before; k < out->count; k++) {
            free(out->items[k].source_url);
            out->items[k].source_url = fw_strdup(page_url);
        }
    }
    fw_buf_free(&raw);
    return FW_OK;
}
