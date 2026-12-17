#include "lrc_providers.h"
#include <ctype.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static const char *YTM_API_KEY = "AIzaSyAO_FJ2SlqU8Q4STEHLGCilw_Y9_11qcW8";
static const char *YTM_CLIENT_VERSION = "1.20250310.01.00";
static const char *YTM_UA = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";

static fw_status ytm_post(lrc_http_ctx *ctx, fw_http_client *hc, const char *endpoint, const char *body_json, yyjson_doc **out_doc, char *err, size_t err_cap) {
    char url[256];
    snprintf(url, sizeof(url), "https://music.youtube.com/youtubei/v1/%s?prettyPrint=false&key=%s", endpoint, YTM_API_KEY);
    fw_http_header hdrs[6] = {
        { "User-Agent", YTM_UA },
        { "x-youtube-client-name", "67" },
        { "x-youtube-client-version", YTM_CLIENT_VERSION },
        { "Origin", "https://music.youtube.com" },
        { "Referer", "https://music.youtube.com/" },
        { "Content-Type", "application/json" }
    };
    bool nf = false;
    return lrc_http_post_json(hc, url, hdrs, 6, body_json, strlen(body_json), "youtube music", ctx->cancel_flag, out_doc, &nf, err, err_cap);
}

static const char *find_lyrics_browse_id(yyjson_val *v) {
    if (!v) return NULL;
    if (yyjson_is_obj(v)) {
        yyjson_val *tab = yyjson_obj_get(v, "tabRenderer");
        if (tab) {
            const char *title = fw_json_str(tab, "title");
            if (title && fw_strcasecmp(title, "lyrics") == 0) {
                yyjson_val *bid = yyjson_ptr_get(tab, "/endpoint/browseEndpoint/browseId");
                const char *s = yyjson_get_str(bid);
                if (s && strncmp(s, "MPLY", 4) == 0) return s;
            }
        }
        yyjson_obj_iter it = yyjson_obj_iter_with(v);
        yyjson_val *k;
        while ((k = yyjson_obj_iter_next(&it)) != NULL) {
            const char *found = find_lyrics_browse_id(yyjson_obj_iter_get_val(k));
            if (found) return found;
        }
    } else if (yyjson_is_arr(v)) {
        size_t idx, max; yyjson_val *it;
        yyjson_arr_foreach(v, idx, max, it) {
            const char *found = find_lyrics_browse_id(it);
            if (found) return found;
        }
    }
    return NULL;
}

static char *innertube_runs_text(yyjson_val *v) {
    if (!v) return NULL;
    const char *st = fw_json_str(v, "simpleText");
    if (st) return fw_strdup(st);
    yyjson_val *runs = yyjson_obj_get(v, "runs");
    if (!runs || !yyjson_is_arr(runs)) return fw_strdup("");
    fw_buf b; fw_buf_init(&b);
    size_t idx, max; yyjson_val *r;
    yyjson_arr_foreach(runs, idx, max, r) {
        const char *t = fw_json_str(r, "text");
        if (t) fw_buf_puts(&b, t);
    }
    return fw_buf_take(&b, NULL);
}

static char *find_music_description_text(yyjson_val *v) {
    if (!v) return NULL;
    if (yyjson_is_obj(v)) {
        yyjson_val *sh = yyjson_obj_get(v, "musicDescriptionShelfRenderer");
        if (sh) {
            yyjson_val *desc = yyjson_obj_get(sh, "description");
            if (desc) {
                char *txt = innertube_runs_text(desc);
                if (txt) {
                    char *chk = fw_strdup(txt);
                    bool non_empty = chk && fw_trim_inplace(chk)[0] != '\0';
                    free(chk);
                    if (non_empty) return txt;
                    free(txt);
                }
            }
        }
        yyjson_obj_iter it = yyjson_obj_iter_with(v);
        yyjson_val *k;
        while ((k = yyjson_obj_iter_next(&it)) != NULL) {
            char *found = find_music_description_text(yyjson_obj_iter_get_val(k));
            if (found) return found;
        }
    } else if (yyjson_is_arr(v)) {
        size_t idx, max; yyjson_val *it;
        yyjson_arr_foreach(v, idx, max, it) {
            char *found = find_music_description_text(it);
            if (found) return found;
        }
    }
    return NULL;
}

static char *ytm_ctx_payload(const char *extra_key, const char *extra_val) {
    yyjson_mut_doc *doc = yyjson_mut_doc_new(NULL);
    yyjson_mut_val *root = yyjson_mut_obj(doc);
    yyjson_mut_doc_set_root(doc, root);
    yyjson_mut_val *ctx = yyjson_mut_obj(doc);
    yyjson_mut_val *cli = yyjson_mut_obj(doc);
    yyjson_mut_obj_add_strcpy(doc, cli, "clientName", "WEB_REMIX");
    yyjson_mut_obj_add_strcpy(doc, cli, "clientVersion", YTM_CLIENT_VERSION);
    yyjson_mut_obj_add_strcpy(doc, cli, "hl", "en");
    yyjson_mut_obj_add_strcpy(doc, cli, "gl", "US");
    yyjson_mut_obj_add_strcpy(doc, cli, "originalUrl", "https://music.youtube.com");
    yyjson_mut_obj_add_val(doc, ctx, "client", cli);
    yyjson_mut_val *usr = yyjson_mut_obj(doc);
    yyjson_mut_obj_add_bool(doc, usr, "lockedSafetyMode", false);
    yyjson_mut_obj_add_val(doc, ctx, "user", usr);
    yyjson_mut_obj_add_val(doc, root, "context", ctx);
    if (extra_key && extra_val) yyjson_mut_obj_add_strcpy(doc, root, extra_key, extra_val);
    char *s = yyjson_mut_write(doc, 0, NULL);
    yyjson_mut_doc_free(doc);
    return s;
}

fw_status lrc_fetch_youtube_music(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap) {
    if (!ctx || !q || !out) return FW_ERR_INVALID;
    if (!lrc_valid_video_id(q->video_id)) return FW_OK;

    char *body1 = ytm_ctx_payload("videoId", q->video_id);
    yyjson_doc *next_doc = NULL;
    fw_status st = ytm_post(ctx, ctx->client, "next", body1, &next_doc, err, err_cap);
    free(body1);
    if (st != FW_OK || !next_doc) return st;

    const char *bid = find_lyrics_browse_id(yyjson_doc_get_root(next_doc));
    char *browse_id = bid ? fw_strdup(bid) : NULL;
    yyjson_doc_free(next_doc);
    if (!browse_id) return FW_OK;

    char *body2 = ytm_ctx_payload("browseId", browse_id);
    free(browse_id);
    yyjson_doc *br_doc = NULL;
    st = ytm_post(ctx, ctx->client, "browse", body2, &br_doc, err, err_cap);
    free(body2);
    if (st != FW_OK || !br_doc) return st;

    char *text = find_music_description_text(yyjson_doc_get_root(br_doc));
    yyjson_doc_free(br_doc);
    if (!text) return FW_OK;

    char *tr = fw_trim_inplace(text);
    char **toks = NULL; size_t nt = 0;
    lrc_tokenize_words(tr, strlen(tr), &toks, &nt);
    lrc_free_tokens(toks, nt);
    bool valid = nt > 0 &&
        fw_strncasecmp(tr, "lyrics not available", 20) != 0 &&
        fw_strncasecmp(tr, "no lyrics", 9) != 0;
    if (valid) {
        const char *title  = (q->title  && q->title[0])  ? q->title  : NULL;
        const char *artist = (q->artist && q->artist[0]) ? q->artist : NULL;
        size_t before = out->count;
        lrc_one("youtube music", tr, title, artist, q->album, out);
        for (size_t i = before; i < out->count; i++) {
            char url[128];
            snprintf(url, sizeof(url), "https://music.youtube.com/watch?v=%s", q->video_id);
            free(out->items[i].source_url);
            out->items[i].source_url = fw_strdup(url);
            lrc_alt_meta_set_str(&out->items[i], "videoId", q->video_id);
        }
    }
    free(text);
    return FW_OK;
}

/* --------------------------------------------------------------- YTM search & oEmbed */
static void collect_video_ids_from_text(const char *s, size_t len, size_t limit, char ***out_ids, size_t *out_count) {
    const char *pat = "\"videoId\":\"";
    size_t plen = 11;
    for (size_t i = 0; i + plen + 12 <= len && *out_count < limit; i++) {
        if (memcmp(s + i, pat, plen) == 0 && s[i + plen + 11] == '"') {
            char id[12];
            memcpy(id, s + i + plen, 11);
            id[11] = '\0';
            if (!lrc_valid_video_id(id)) continue;
            bool dup = false;
            for (size_t k = 0; k < *out_count; k++) if (strcmp((*out_ids)[k], id) == 0) { dup = true; break; }
            if (!dup) {
                char **na = (char **)realloc(*out_ids, (*out_count + 1) * sizeof(char *));
                if (na) { *out_ids = na; na[(*out_count)++] = fw_strdup(id); }
            }
            i += plen + 11;
        }
    }
}

fw_status lrc_ytm_search_ids(lrc_http_ctx *ctx, const char *title, const char *artist, size_t limit, char ***out_ids, size_t *out_count) {
    *out_ids = NULL; *out_count = 0;
    if (!ctx || limit == 0) return FW_OK;
    if (limit > 16) limit = 16;
    fw_buf q; fw_buf_init(&q);
    fw_buf_printf(&q, "%s %s", title ? title : "", artist ? artist : "");
    char *tr = fw_trim_inplace(q.data ? q.data : "");
    if (!tr[0]) { fw_buf_free(&q); return FW_OK; }

    char *body = ytm_ctx_payload("query", tr);
    fw_buf_free(&q);
    yyjson_doc *doc = NULL;
    char err[128];
    if (ytm_post(ctx, ctx->fast, "search", body, &doc, err, sizeof(err)) == FW_OK && doc) {
        size_t jlen = 0;
        char *jstr = yyjson_write(doc, 0, &jlen);
        if (jstr) {
            collect_video_ids_from_text(jstr, jlen, limit, out_ids, out_count);
            free(jstr);
        }
        yyjson_doc_free(doc);
    }
    free(body);
    return FW_OK;
}

static bool ci_prefix(const char *s, size_t rem, const char *kw) {
    size_t kl = strlen(kw);
    return rem >= kl && fw_strncasecmp(s, kw, kl) == 0;
}

char *lrc_clean_yt_oembed_title(const char *raw_title, const char *artist) {
    if (!raw_title) return fw_strdup("");
    char *copy = fw_strdup(raw_title);
    char *cleaned = fw_trim_inplace(copy);
    if (artist && artist[0]) {
        char *na = lrc_normalize(artist);
        static const char *SEPS[3] = { " - ", "\xE2\x80\x93", "\xE2\x80\x94" }; /* - , – , — */
        for (int i = 0; i < 3; i++) {
            const char *sep = strstr(cleaned, SEPS[i]);
            if (!sep && i > 0) {
                char sp_sep[16]; snprintf(sp_sep, sizeof(sp_sep), " %s ", SEPS[i]);
                sep = strstr(cleaned, sp_sep);
            }
            if (sep) {
                char *pfx = fw_strndup(cleaned, (size_t)(sep - cleaned));
                char *np = lrc_normalize(pfx);
                const char *rest = sep + (i == 0 ? 3 : strlen(SEPS[i]));
                while (*rest && isspace((unsigned char)*rest)) rest++;
                bool match = np && na && strcmp(np, na) == 0 && rest[0] != '\0';
                free(pfx); free(np);
                if (match) {
                    memmove(cleaned, rest, strlen(rest) + 1);
                    break;
                }
            }
        }
        free(na);
    }

    /* Strip video-noise bracketed tags: (Official Video), [4K Remaster], (Lyrics Video), (Visualizer), (MV) */
    fw_buf out; fw_buf_init(&out);
    size_t len = strlen(cleaned);
    for (size_t i = 0; i < len; ) {
        char c = cleaned[i];
        if (c == '(' || c == '[' ||
            (i + 3 <= len && (uint8_t)c == 0xEF && (uint8_t)cleaned[i+1] == 0xBC && ((uint8_t)cleaned[i+2] == 0x88 || (uint8_t)cleaned[i+2] == 0xBB))) {
            size_t close = i + 1;
            while (close < len && cleaned[close] != ')' && cleaned[close] != ']') {
                if (close + 3 <= len && (uint8_t)cleaned[close] == 0xEF && (uint8_t)cleaned[close+1] == 0xBC &&
                    ((uint8_t)cleaned[close+2] == 0x89 || (uint8_t)cleaned[close+2] == 0xBD)) break;
                close++;
            }
            if (close < len) {
                size_t inner_start = (c == '(' || c == '[') ? i + 1 : i + 3;
                size_t inner_len = close - inner_start;
                while (inner_len > 0 && isspace((unsigned char)cleaned[inner_start])) { inner_start++; inner_len--; }
                while (inner_len > 0 && isspace((unsigned char)cleaned[inner_start + inner_len - 1])) inner_len--;
                const char *in = cleaned + inner_start;
                bool noise =
                    ci_prefix(in, inner_len, "official") ||
                    ci_prefix(in, inner_len, "music video") ||
                    ci_prefix(in, inner_len, "lyric video") ||
                    ci_prefix(in, inner_len, "lyrics video") ||
                    (inner_len == 10 && fw_strncasecmp(in, "visualizer", 10) == 0) ||
                    ci_prefix(in, inner_len, "4k") ||
                    ci_prefix(in, inner_len, "hd") ||
                    (inner_len == 3 && fw_strncasecmp(in, "uhd", 3) == 0) ||
                    (inner_len == 2 && fw_strncasecmp(in, "mv", 2) == 0) ||
                    (inner_len == 3 && fw_strncasecmp(in, "m/v", 3) == 0);
                if (noise) {
                    /* also trim preceding spaces in out */
                    while (out.len > 0 && isspace((unsigned char)out.data[out.len - 1])) out.data[--out.len] = '\0';
                    size_t next = (cleaned[close] == ')' || cleaned[close] == ']') ? close + 1 : close + 3;
                    i = next;
                    continue;
                }
            }
        }
        fw_buf_putc(&out, cleaned[i++]);
    }
    free(copy);
    char *res = fw_buf_take(&out, NULL);
    fw_trim_inplace(res);
    return res;
}

fw_status lrc_ytm_oembed_meta(lrc_http_ctx *ctx, const char *video_id, char **out_title, char **out_artist) {
    *out_title = NULL; *out_artist = NULL;
    if (!ctx || !lrc_valid_video_id(video_id)) return FW_ERR_INVALID;
    char url[256];
    snprintf(url, sizeof(url), "https://www.youtube.com/oembed?url=https%%3A%%2F%%2Fmusic.youtube.com%%2Fwatch%%3Fv%%3D%s&format=json", video_id);
    yyjson_doc *doc = NULL; bool nf = false;
    if (lrc_http_get_json(ctx->fast, url, NULL, 0, "youtube-oembed", ctx->cancel_flag, &doc, &nf, NULL, 0) != FW_OK || nf || !doc) {
        if (doc) yyjson_doc_free(doc);
        return FW_ERR_NOT_FOUND;
    }
    yyjson_val *r = yyjson_doc_get_root(doc);
    const char *rt = fw_json_str(r, "title");
    const char *ra = fw_json_str(r, "author_name");
    if (!rt || !ra) { yyjson_doc_free(doc); return FW_ERR_NOT_FOUND; }

    char *acopy = fw_strdup(ra);
    char *atr = fw_trim_inplace(acopy);
    size_t al = strlen(atr);
    if (al > 8 && strcmp(atr + al - 8, " - Topic") == 0) atr[al - 8] = '\0';
    else if (al > 4 && strcmp(atr + al - 4, "VEVO") == 0) atr[al - 4] = '\0';
    atr = fw_trim_inplace(atr);

    char *ct = lrc_clean_yt_oembed_title(rt, atr);
    if (ct && ct[0] && atr[0]) {
        *out_title = ct;
        *out_artist = fw_strdup(atr);
    } else {
        free(ct);
    }
    free(acopy);
    yyjson_doc_free(doc);
    return (*out_title && *out_artist) ? FW_OK : FW_ERR_NOT_FOUND;
}
