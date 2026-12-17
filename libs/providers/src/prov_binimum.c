#include "lrc_providers.h"
#include <ctype.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static bool non_ws(const char *s) {
    if (!s) return false;
    while (*s) { if (!isspace((unsigned char)*s)) return true; s++; }
    return false;
}

typedef struct bini_res_item {
    char *lyrics_url;
    char *track_name;
    char *artist_name;
    char *album_name;
    char *timing_type;
    char *isrc;
    uint8_t rank;
} bini_res_item;

static int cmp_bini_rank(const void *pa, const void *pb) {
    const bini_res_item *a = (const bini_res_item *)pa;
    const bini_res_item *b = (const bini_res_item *)pb;
    return (a->rank < b->rank) ? -1 : (a->rank > b->rank ? 1 : 0);
}

static void collect_bini_items(yyjson_doc *doc, bini_res_item **arr, size_t *count) {
    if (!doc) return;
    yyjson_val *res = yyjson_obj_get(yyjson_doc_get_root(doc), "results");
    if (!res || !yyjson_is_arr(res)) return;
    size_t idx, max; yyjson_val *it;
    yyjson_arr_foreach(res, idx, max, it) {
        const char *url = fw_json_str(it, "lyricsUrl");
        if (!url || !url[0]) continue;
        bool dup = false;
        for (size_t i = 0; i < *count; i++) {
            if (strcmp((*arr)[i].lyrics_url, url) == 0) { dup = true; break; }
        }
        if (dup) continue;
        bini_res_item *na = (bini_res_item *)realloc(*arr, (*count + 1) * sizeof(*na));
        if (!na) continue;
        *arr = na;
        bini_res_item *dst = &na[(*count)++];
        memset(dst, 0, sizeof(*dst));
        dst->lyrics_url  = fw_strdup(url);
        const char *s;
        if ((s = fw_json_str(it, "track_name"))  != NULL) dst->track_name  = fw_strdup(s);
        if ((s = fw_json_str(it, "artist_name")) != NULL) dst->artist_name = fw_strdup(s);
        if ((s = fw_json_str(it, "album_name"))  != NULL) dst->album_name  = fw_strdup(s);
        if ((s = fw_json_str(it, "timing_type")) != NULL) dst->timing_type = fw_strdup(s);
        if ((s = fw_json_str(it, "isrc"))        != NULL) dst->isrc        = fw_strdup(s);
        dst->rank = (dst->timing_type && strcmp(dst->timing_type, "word") == 0) ? 0
                  : (dst->timing_type && strcmp(dst->timing_type, "line") == 0) ? 1 : 2;
    }
}

typedef struct bini_dl_task {
    lrc_http_ctx        *ctx;
    const lrc_query     *q;
    const bini_res_item *item;
    lrc_alt_list         out;
} bini_dl_task;

static int bini_dl_worker(void *arg) {
    bini_dl_task *t = (bini_dl_task *)arg;
    fw_buf body;
    int code = 0;
    if (lrc_http_get_text(t->ctx->client, t->item->lyrics_url, NULL, 0, "binimum", 2 * 1024 * 1024,
                          t->ctx->cancel_flag, &body, &code, NULL, 0) == FW_OK &&
        code >= 200 && code < 300 && body.data && body.len > 0) {
        const char *rt = non_ws(t->item->track_name)  ? t->item->track_name  : (t->q->title  && t->q->title[0]  ? t->q->title  : NULL);
        const char *ra = non_ws(t->item->artist_name) ? t->item->artist_name : (t->q->artist && t->q->artist[0] ? t->q->artist : NULL);
        const char *rb = non_ws(t->item->album_name)  ? t->item->album_name  : t->q->album;
        size_t before = t->out.count;
        lrc_one("binimum", body.data, rt, ra, rb, &t->out);
        for (size_t i = before; i < t->out.count; i++) {
            lrc_alt *a = &t->out.items[i];
            if (t->item->timing_type) lrc_alt_meta_set_str(a, "timing_type", t->item->timing_type);
            if (lrc_valid_isrc(t->item->isrc)) lrc_alt_meta_set_str(a, "isrc", t->item->isrc);
            free(a->source_url);
            a->source_url = fw_strdup(t->item->lyrics_url);
        }
    }
    fw_buf_free(&body);
    return 0;
}

static fw_status binimum_api_search(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out) {
    yyjson_doc *isrc_doc = NULL, *title_doc = NULL;
    if (lrc_valid_isrc(q->isrc)) {
        const char *ks[] = { "isrc" }; const char *vs[] = { q->isrc };
        char *u = lrc_url_with_query("https://lyrics-api.binimum.org/", ks, vs, 1, false);
        bool nf = false;
        lrc_http_get_json(ctx->client, u, NULL, 0, "binimum", ctx->cancel_flag, &isrc_doc, &nf, NULL, 0);
        free(u);
    }
    if (non_ws(q->title) && non_ws(q->artist)) {
        const char *ks[4] = { "track", "artist", NULL, NULL };
        const char *vs[4] = { q->title, q->artist, NULL, NULL };
        char dbuf[32]; size_t n = 2;
        if (q->album) { ks[n] = "album"; vs[n] = q->album; n++; }
        if (q->has_duration_ms) { snprintf(dbuf, sizeof(dbuf), "%llu", (unsigned long long)(q->duration_ms / 1000ULL)); ks[n] = "duration"; vs[n] = dbuf; n++; }
        char *u = lrc_url_with_query("https://lyrics-api.binimum.org/", ks, vs, n, false);
        bool nf = false;
        lrc_http_get_json(ctx->client, u, NULL, 0, "binimum", ctx->cancel_flag, &title_doc, &nf, NULL, 0);
        free(u);
    }

    bini_res_item *items = NULL;
    size_t count = 0;
    collect_bini_items(isrc_doc, &items, &count);
    collect_bini_items(title_doc, &items, &count);
    if (isrc_doc) yyjson_doc_free(isrc_doc);
    if (title_doc) yyjson_doc_free(title_doc);

    if (count == 0 && non_ws(q->title) && non_ws(q->artist)) {
        size_t palen = 0; const char *pap = lrc_primary_artist(q->artist, &palen);
        char *pa = fw_strndup(pap, palen);
        char *bt = lrc_strip_parens(q->title);
        char *ct = bt ? fw_trim_inplace(bt) : "";
        if ((pa && strcmp(pa, q->artist) != 0) || strcmp(ct, q->title) != 0) {
            const char *ks[2] = { "track", "artist" }; const char *vs[2] = { ct, pa ? pa : "" };
            char *u = lrc_url_with_query("https://lyrics-api.binimum.org/", ks, vs, 2, false);
            yyjson_doc *rdoc = NULL; bool nf = false;
            if (lrc_http_get_json(ctx->client, u, NULL, 0, "binimum", ctx->cancel_flag, &rdoc, &nf, NULL, 0) == FW_OK && rdoc) {
                collect_bini_items(rdoc, &items, &count);
                yyjson_doc_free(rdoc);
            }
            free(u);
        }
        free(pa); free(bt);
    }

    if (count > 1) qsort(items, count, sizeof(bini_res_item), cmp_bini_rank);

    bini_dl_task tasks[5];
    fw_thread ths[5];
    size_t nt = 0;
    for (size_t i = 0; i < count && nt < 5; i++) {
        if (!lrc_is_safe_https_url(items[i].lyrics_url)) continue;
        memset(&tasks[nt], 0, sizeof(tasks[nt]));
        tasks[nt].ctx = ctx; tasks[nt].q = q; tasks[nt].item = &items[i];
        if (fw_thread_start(&ths[nt], bini_dl_worker, &tasks[nt]) == FW_OK) nt++;
    }
    for (size_t i = 0; i < nt; i++) {
        fw_thread_join(&ths[i]);
        for (size_t j = 0; j < tasks[i].out.count; j++) lrc_alt_list_push(out, &tasks[i].out.items[j]);
        free(tasks[i].out.items);
    }
    for (size_t i = 0; i < count; i++) {
        free(items[i].lyrics_url); free(items[i].track_name);
        free(items[i].artist_name); free(items[i].album_name);
        free(items[i].timing_type); free(items[i].isrc);
    }
    free(items);
    return FW_OK;
}

static fw_status lrc_red_search(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap) {
    char *isrc_found = lrc_valid_isrc(q->isrc) ? fw_strdup(q->isrc) : NULL;
    if (!isrc_found && (non_ws(q->title) || non_ws(q->artist))) {
        char *wt = lrc_normalize_folded(q->title);
        char *wa = lrc_normalize_folded(q->artist);
        size_t palen = 0; const char *pap = lrc_primary_artist(q->artist, &palen);
        char *pa_str = fw_strndup(pap, palen);
        char *pwa = lrc_normalize_folded(pa_str);
        char *bt = lrc_strip_parens(q->title);
        char *ct = bt ? fw_trim_inplace(bt) : "";

        fw_buf q1, q2; fw_buf_init(&q1); fw_buf_init(&q2);
        fw_buf_printf(&q1, "%s %s", q->title ? q->title : "", q->artist ? q->artist : "");
        fw_buf_printf(&q2, "%s %s", ct, pa_str ? pa_str : "");
        const char *cands[3] = { fw_trim_inplace(q1.data), fw_trim_inplace(q2.data), ct };

        for (int ci = 0; ci < 3 && !isrc_found; ci++) {
            if (!cands[ci] || !cands[ci][0]) continue;
            bool dup = false;
            for (int p = 0; p < ci; p++) if (strcmp(cands[p], cands[ci]) == 0) { dup = true; break; }
            if (dup) continue;

            const char *ks[1] = { "q" }; const char *vs[1] = { cands[ci] };
            char *u = lrc_url_with_query("https://lrc.red/search.json", ks, vs, 1, false);
            yyjson_doc *sdoc = NULL; bool nf = false;
            if (u && lrc_http_get_json(ctx->client, u, NULL, 0, "binimum", ctx->cancel_flag, &sdoc, &nf, NULL, 0) == FW_OK && sdoc) {
                yyjson_val *hits = yyjson_obj_get(yyjson_doc_get_root(sdoc), "hits");
                if (hits && yyjson_is_arr(hits)) {
                    size_t idx, max; yyjson_val *hit;
                    yyjson_arr_foreach(hits, idx, max, hit) {
                        const char *hi = fw_json_str(hit, "isrc");
                        if (!lrc_valid_isrc(hi)) continue;
                        char *ht = lrc_normalize_folded(fw_json_str(hit, "title"));
                        char *ha = lrc_normalize_folded(fw_json_str(hit, "artist"));
                        bool tok = (!wt || !wt[0]) || (ht && strcmp(ht, wt) == 0);
                        bool aok = (!wa || !wa[0]) || (ha && (strstr(ha, wa) || strstr(wa, ha) ||
                                    (pwa && pwa[0] && (strstr(ha, pwa) || strstr(pwa, ha)))));
                        free(ht); free(ha);
                        if (tok && aok) { isrc_found = fw_strdup(hi); break; }
                    }
                }
                yyjson_doc_free(sdoc);
            }
            free(u);
        }
        fw_buf_free(&q1); fw_buf_free(&q2);
        free(wt); free(wa); free(pa_str); free(pwa); free(bt);
    }
    if (!isrc_found) return FW_OK;

    char url[128];
    snprintf(url, sizeof(url), "https://lrc.red/s/%s.json", isrc_found);
    yyjson_doc *tdoc = NULL; bool nf = false;
    fw_status st = lrc_http_get_json(ctx->client, url, NULL, 0, "binimum", ctx->cancel_flag, &tdoc, &nf, err, err_cap);
    if (st != FW_OK || nf || !tdoc) {
        if (tdoc) yyjson_doc_free(tdoc);
        free(isrc_found);
        return (st == FW_OK) ? FW_OK : st;
    }

    yyjson_val *tr = yyjson_doc_get_root(tdoc);
    const char *title = fw_json_str(tr, "title");
    if (!title) { yyjson_doc_free(tdoc); free(isrc_found); return FW_OK; }
    const char *artist = fw_json_str(tr, "artist"); if (!artist) artist = q->artist;
    const char *album  = fw_json_str(tr, "album");  if (!album)  album  = q->album;

    yyjson_val *files = yyjson_obj_get(tr, "files");
    bool has_lrc = files && yyjson_obj_get(files, "lrc") && !yyjson_is_null(yyjson_obj_get(files, "lrc"));
    static const char *EXTS[2] = { "ttml", "lrc" };
    for (int ei = 0; ei < 2; ei++) {
        if (ei == 1 && !has_lrc) continue;
        char eurl[128];
        snprintf(eurl, sizeof(eurl), "https://lrc.red/s/%s.%s", isrc_found, EXTS[ei]);
        fw_buf body; int code = 0;
        fw_status fst = lrc_http_get_text(ctx->client, eurl, NULL, 0, "binimum", 2 * 1024 * 1024, ctx->cancel_flag, &body, &code, err, err_cap);
        if (fst == FW_OK && code >= 200 && code < 300 && body.data) {
            size_t before = out->count;
            lrc_one("binimum", body.data, title, artist, album, out);
            for (size_t i = before; i < out->count; i++) {
                lrc_alt *a = &out->items[i];
                free(a->source_url); a->source_url = fw_strdup(eurl);
                lrc_alt_meta_set_str(a, "isrc", isrc_found);
                lrc_alt_meta_set_str(a, "file_url", eurl);
                static const char *MK[5] = { "duration", "language", "songwriters", "sync", "page" };
                static const char *DK[5] = { "duration_seconds", "language", "songwriters", "lrc_red_sync", "page" };
                for (int m = 0; m < 5; m++) {
                    yyjson_val *mv = yyjson_obj_get(tr, MK[m]);
                    if (mv) {
                        char *s = yyjson_val_write(mv, 0, NULL);
                        if (s) { lrc_alt_meta_set_raw_json(a, DK[m], s); free(s); }
                    }
                }
            }
        }
        fw_buf_free(&body);
    }

    yyjson_doc_free(tdoc);
    free(isrc_found);
    return FW_OK;
}

fw_status lrc_fetch_binimum(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap) {
    if (!ctx || !q || !out) return FW_ERR_INVALID;
    size_t before = out->count;
    binimum_api_search(ctx, q, out);
    char lerr[256] = {0};
    fw_status lst = lrc_red_search(ctx, q, out, lerr, sizeof(lerr));
    if (lst != FW_OK && out->count == before) {
        if (err && err_cap) snprintf(err, err_cap, "%s", lerr);
        return lst;
    }
    return FW_OK;
}
