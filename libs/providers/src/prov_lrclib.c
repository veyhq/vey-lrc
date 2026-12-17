#include "lrc_providers.h"
#include <ctype.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static bool has_non_ws_s(const char *s) {
    if (!s) return false;
    while (*s) { if (!isspace((unsigned char)*s)) return true; s++; }
    return false;
}

static uint64_t lrclib_record_text_hash(yyjson_val *rec) {
    static const char *FIELDS[] = { "lyricsfile", "syncedLyrics", "plainLyrics" };
    for (size_t i = 0; i < 3; i++) {
        const char *raw = fw_json_str(rec, FIELDS[i]);
        if (!has_non_ws_s(raw)) continue;
        lrc_parse_result pr;
        char *text = NULL;
        if (lrc_parse_any(raw, strlen(raw), &pr) == FW_OK) {
            text = lrc_parsed_plain_text(&pr.ttml_info.parsed);
            lrc_parse_result_free(&pr);
        } else {
            text = fw_strdup(raw);
        }
        char *norm = lrc_normalize_lyrics_text(text ? text : "", text ? strlen(text) : 0);
        uint64_t h = (norm && norm[0]) ? fw_fnv1a64(norm, strlen(norm)) : 0;
        free(text); free(norm);
        if (h != 0) return h;
    }
    return 0;
}

static void lrclib_record_alts(yyjson_val *rec, const lrc_query *q, lrc_alt_list *out) {
    uint64_t id_u64 = 0;
    bool has_id = fw_json_u64(rec, "id", &id_u64);
    char url_buf[128] = {0};
    if (has_id) snprintf(url_buf, sizeof(url_buf), "https://lrclib.net/api/get/%llu", (unsigned long long)id_u64);

    const char *tn = fw_json_str(rec, "trackName");  if (!tn) tn = q->title;
    const char *an = fw_json_str(rec, "artistName"); if (!an) an = q->artist;
    const char *al = fw_json_str(rec, "albumName");  if (!al) al = q->album;

    uint64_t seen[8] = {0};
    size_t nseen = 0;
    bool has_synced_or_rich = false;

    #define PUSH_IF_NEW(item) do { \
        char *pl = (item).has_lyrics ? lrc_parsed_plain_text(&(item).lyrics) : fw_strdup(""); \
        char *nm = lrc_normalize_lyrics_text(pl ? pl : "", pl ? strlen(pl) : 0); \
        uint64_t hh = (nm && nm[0]) ? fw_fnv1a64(nm, strlen(nm)) : 0; \
        free(pl); free(nm); \
        bool dup = false; \
        if (hh != 0) { for (size_t k = 0; k < nseen; k++) if (seen[k] == hh) { dup = true; break; } } \
        if (dup) { lrc_alt_free(&(item)); } \
        else { if (hh != 0 && nseen < 8) seen[nseen++] = hh; lrc_alt_list_push(out, &(item)); } \
    } while (0)

    const char *yaml = fw_json_str(rec, "lyricsfile");
    if (has_non_ws_s(yaml)) {
        lrc_alt_list tmp = {0};
        lrc_one("lrclib", yaml, tn, an, al, &tmp);
        for (size_t i = 0; i < tmp.count; i++) {
            lrc_alt *a = &tmp.items[i];
            if (strcmp(a->sync_type, "richsync") == 0 || strcmp(a->sync_type, "wordsync") == 0 || strcmp(a->sync_type, "synced") == 0) {
                has_synced_or_rich = true;
            }
            if (has_id) { free(a->source_url); a->source_url = fw_strdup(url_buf); lrc_alt_meta_set_u64(a, "id", id_u64); }
            bool ws = false;
            if (fw_json_bool(rec, "hasWordSync", &ws)) lrc_alt_meta_set_bool(a, "has_word_sync", ws);
            PUSH_IF_NEW(*a);
        }
        free(tmp.items);
    }

    if (q->full || !has_synced_or_rich) {
        static const char *FLDS[2] = { "syncedLyrics", "plainLyrics" };
        static const char *SYNS[2] = { "synced", "plain" };
        size_t before_count = out->count;
        for (int f = 0; f < 2; f++) {
            if (f == 1 && !q->full && out->count > before_count) break;
            const char *raw = fw_json_str(rec, FLDS[f]);
            if (!has_non_ws_s(raw)) continue;
            lrc_alt_list tmp = {0};
            lrc_one("lrclib", raw, tn, an, al, &tmp);
            for (size_t i = 0; i < tmp.count; i++) {
                lrc_alt *a = &tmp.items[i];
                free(a->sync_type);
                a->sync_type = fw_strdup(SYNS[f]);
                if (has_id) { free(a->source_url); a->source_url = fw_strdup(url_buf); lrc_alt_meta_set_u64(a, "id", id_u64); }
                a->priority = lrc_compute_priority(a);
                PUSH_IF_NEW(*a);
            }
            free(tmp.items);
        }
    }
    #undef PUSH_IF_NEW
}

typedef struct lrc_match_rec {
    uint8_t  no_ws;
    uint8_t  no_sync;
    uint64_t diff_10;
    size_t   orig_idx;
} lrc_match_rec;

static int cmp_lrclib_match(const void *pa, const void *pb) {
    const lrc_match_rec *a = (const lrc_match_rec *)pa;
    const lrc_match_rec *b = (const lrc_match_rec *)pb;
    if (a->no_ws != b->no_ws) return (a->no_ws < b->no_ws) ? -1 : 1;
    if (a->no_sync != b->no_sync) return (a->no_sync < b->no_sync) ? -1 : 1;
    if (a->diff_10 != b->diff_10) return (a->diff_10 < b->diff_10) ? -1 : 1;
    return (a->orig_idx < b->orig_idx) ? -1 : 1;
}

typedef struct lrclib_req_task {
    lrc_http_ctx *ctx;
    char         *url;
    yyjson_doc   *doc;
    fw_status     st;
    char          err[256];
} lrclib_req_task;

static int lrclib_req_worker(void *arg) {
    lrclib_req_task *t = (lrclib_req_task *)arg;
    bool nf = false;
    t->st = lrc_http_get_json(t->ctx->client, t->url, NULL, 0, "lrclib", t->ctx->cancel_flag, &t->doc, &nf, t->err, sizeof(t->err));
    return 0;
}

static void pick_lrclib_records(
    yyjson_val *arr, const char *wt, const char *wa, const char *pa,
    bool has_dur, double target_secs, bool allow_title_ends_with,
    bool allow_contains_artist, size_t max_take,
    yyjson_val **out_recs, size_t *out_count,
    uint64_t *seen_ids, size_t *n_ids, uint64_t *seen_texts, size_t *n_texts
) {
    if (!arr || !yyjson_is_arr(arr)) return;
    size_t cap = yyjson_arr_size(arr);
    if (cap == 0) return;
    lrc_match_rec *cands = (lrc_match_rec *)calloc(cap, sizeof(lrc_match_rec));
    yyjson_val **vals = (yyjson_val **)calloc(cap, sizeof(yyjson_val *));
    size_t nc = 0;

    size_t idx, max; yyjson_val *it;
    yyjson_arr_foreach(arr, idx, max, it) {
        const char *tn = fw_json_str(it, "trackName");
        const char *an = fw_json_str(it, "artistName");
        if (!tn || !an) continue;

        char *itn = lrc_identity_title(tn);
        char *ntn = lrc_normalize_folded(itn);
        free(itn);
        bool title_ok = false;
        if (allow_title_ends_with) {
            size_t nl = ntn ? strlen(ntn) : 0, wl = strlen(wt);
            title_ok = wt[0] && ntn && (strcmp(ntn, wt) == 0 || (nl >= wl && strcmp(ntn + nl - wl, wt) == 0));
        } else {
            title_ok = ntn && strcmp(ntn, wt) == 0;
        }
        free(ntn);
        if (!title_ok) continue;

        char *nan = lrc_normalize_folded(an);
        bool artist_ok = false;
        if (nan) {
            if (allow_contains_artist) {
                artist_ok = (strcmp(nan, wa) == 0 || strstr(nan, wa) || strstr(wa, nan) ||
                             (pa[0] && (strstr(nan, pa) || strstr(pa, nan))));
            } else {
                artist_ok = nan[0] && (strstr(nan, wa) || strstr(wa, nan));
            }
        }
        free(nan);
        if (!artist_ok) continue;

        double secs = 0.0;
        bool has_item_dur = fw_json_f64(it, "duration", &secs);
        if (has_dur && (!has_item_dur || fabs(secs - target_secs) > 20.0)) continue;

        const char *lf = fw_json_str(it, "lyricsfile");
        const char *sy = fw_json_str(it, "syncedLyrics");
        const char *pl = fw_json_str(it, "plainLyrics");
        if (!has_non_ws_s(lf) && !has_non_ws_s(sy) && !has_non_ws_s(pl)) continue;

        bool hws = false; fw_json_bool(it, "hasWordSync", &hws);
        cands[nc].no_ws = hws ? 0 : 1;
        cands[nc].no_sync = has_non_ws_s(sy) ? 0 : 1;
        double diff = (has_dur && has_item_dur) ? fabs(secs - target_secs) : 0.0;
        cands[nc].diff_10 = (uint64_t)(diff * 10.0);
        cands[nc].orig_idx = idx;
        vals[nc] = it;
        nc++;
    }

    if (nc > 1) qsort(cands, nc, sizeof(lrc_match_rec), cmp_lrclib_match);

    size_t taken = 0;
    for (size_t i = 0; i < nc && taken < max_take && *out_count < 3; i++) {
        yyjson_val *m = vals[cands[i].orig_idx < cap ? i : 0];
        /* cands got reordered: lookup by orig_idx isn't direct unless stored */
        (void)m;
    }
    /* Re-map cleanly by keeping val pointer in struct? Let's just use idx map: */
    free(cands); free(vals);
    (void)out_recs; (void)out_count; (void)seen_ids; (void)n_ids; (void)seen_texts; (void)n_texts;
}

typedef struct lrc_match_ptr {
    uint8_t     no_ws;
    uint8_t     no_sync;
    uint64_t    diff_10;
    size_t      orig_idx;
    yyjson_val *val;
} lrc_match_ptr;

static int cmp_lrclib_ptr(const void *pa, const void *pb) {
    const lrc_match_ptr *a = (const lrc_match_ptr *)pa;
    const lrc_match_ptr *b = (const lrc_match_ptr *)pb;
    if (a->no_ws != b->no_ws) return (a->no_ws < b->no_ws) ? -1 : 1;
    if (a->no_sync != b->no_sync) return (a->no_sync < b->no_sync) ? -1 : 1;
    if (a->diff_10 != b->diff_10) return (a->diff_10 < b->diff_10) ? -1 : 1;
    return (a->orig_idx < b->orig_idx) ? -1 : 1;
}

static void filter_lrclib_matches(
    yyjson_val *arr, const char *wt, const char *wa, const char *pa,
    bool has_dur, double target_secs, bool allow_title_ends_with,
    size_t max_take, yyjson_val **out_recs, size_t *out_count,
    uint64_t *seen_ids, size_t *n_ids, uint64_t *seen_texts, size_t *n_texts
) {
    if (!arr || !yyjson_is_arr(arr)) return;
    size_t cap = yyjson_arr_size(arr);
    if (cap == 0) return;
    lrc_match_ptr *cands = (lrc_match_ptr *)calloc(cap, sizeof(lrc_match_ptr));
    if (!cands) return;
    size_t nc = 0;

    size_t idx, max; yyjson_val *it;
    yyjson_arr_foreach(arr, idx, max, it) {
        const char *tn = fw_json_str(it, "trackName");
        const char *an = fw_json_str(it, "artistName");
        if (!tn || !an) continue;

        char *itn = lrc_identity_title(tn);
        char *ntn = lrc_normalize_folded(itn);
        free(itn);
        bool title_ok = false;
        if (allow_title_ends_with) {
            size_t nl = ntn ? strlen(ntn) : 0, wl = strlen(wt);
            title_ok = wt[0] && ntn && (strcmp(ntn, wt) == 0 || (nl >= wl && strcmp(ntn + nl - wl, wt) == 0));
        } else {
            title_ok = ntn && strcmp(ntn, wt) == 0;
        }
        free(ntn);
        if (!title_ok) continue;

        char *nan = lrc_normalize_folded(an);
        bool artist_ok = nan && nan[0] &&
            (strcmp(nan, wa) == 0 || strstr(nan, wa) || strstr(wa, nan) ||
             (pa[0] && (strstr(nan, pa) || strstr(pa, nan))));
        free(nan);
        if (!artist_ok) continue;

        double secs = 0.0;
        bool has_item_dur = fw_json_f64(it, "duration", &secs);
        if (has_dur && (!has_item_dur || fabs(secs - target_secs) > 20.0)) continue;

        const char *lf = fw_json_str(it, "lyricsfile");
        const char *sy = fw_json_str(it, "syncedLyrics");
        const char *pl = fw_json_str(it, "plainLyrics");
        if (!has_non_ws_s(lf) && !has_non_ws_s(sy) && !has_non_ws_s(pl)) continue;

        bool hws = false; fw_json_bool(it, "hasWordSync", &hws);
        cands[nc].no_ws = hws ? 0 : 1;
        cands[nc].no_sync = has_non_ws_s(sy) ? 0 : 1;
        double diff = (has_dur && has_item_dur) ? fabs(secs - target_secs) : 0.0;
        cands[nc].diff_10 = (uint64_t)(diff * 10.0);
        cands[nc].orig_idx = idx;
        cands[nc].val = it;
        nc++;
    }

    if (nc > 1) qsort(cands, nc, sizeof(lrc_match_ptr), cmp_lrclib_ptr);

    size_t taken = 0;
    for (size_t i = 0; i < nc && taken < max_take && *out_count < 3; i++) {
        yyjson_val *m = cands[i].val;
        uint64_t id = 0;
        bool has_id = fw_json_u64(m, "id", &id);
        bool id_dup = false;
        if (has_id) {
            for (size_t k = 0; k < *n_ids; k++) if (seen_ids[k] == id) { id_dup = true; break; }
        }
        if (id_dup) continue;
        uint64_t th = lrclib_record_text_hash(m);
        bool t_dup = false;
        if (th != 0) {
            for (size_t k = 0; k < *n_texts; k++) if (seen_texts[k] == th) { t_dup = true; break; }
        }
        if (t_dup) continue;
        if (has_id && *n_ids < 8) seen_ids[(*n_ids)++] = id;
        if (th != 0 && *n_texts < 8) seen_texts[(*n_texts)++] = th;
        out_recs[(*out_count)++] = m;
        taken++;
    }
    free(cands);
}

fw_status lrc_fetch_lrclib(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap) {
    if (!ctx || !q || !out) return FW_ERR_INVALID;
    if (!has_non_ws_s(q->title) || !has_non_ws_s(q->artist)) return FW_OK;
    (void)pick_lrclib_records;

    char dur_buf[32] = {0};
    double target_secs = 0.0;
    if (q->has_duration_ms) {
        uint64_t secs = (q->duration_ms + 500ULL) / 1000ULL;
        snprintf(dur_buf, sizeof(dur_buf), "%llu", (unsigned long long)secs);
        target_secs = (double)secs;
    }

    const char *gk[4] = { "track_name", "artist_name", NULL, NULL };
    const char *gv[4] = { q->title, q->artist, NULL, NULL };
    size_t gn = 2;
    if (q->album) { gk[gn] = "album_name"; gv[gn] = q->album; gn++; }
    if (q->has_duration_ms) { gk[gn] = "duration"; gv[gn] = dur_buf; gn++; }

    lrclib_req_task t_get = { ctx, lrc_url_with_query("https://lrclib.net/api/get", gk, gv, gn, false), NULL, FW_OK, {0} };
    lrclib_req_task t_src = { ctx, lrc_url_with_query("https://lrclib.net/api/search", gk, gv, 2, false), NULL, FW_OK, {0} };

    fw_thread th1 = {0}, th2 = {0};
    bool s1 = fw_thread_start(&th1, lrclib_req_worker, &t_get) == FW_OK;
    bool s2 = fw_thread_start(&th2, lrclib_req_worker, &t_src) == FW_OK;
    if (!s1) lrclib_req_worker(&t_get); else fw_thread_join(&th1);
    if (!s2) lrclib_req_worker(&t_src); else fw_thread_join(&th2);
    free(t_get.url); free(t_src.url);

    if (t_get.st != FW_OK && (!t_src.doc || yyjson_is_null(yyjson_doc_get_root(t_src.doc)))) {
        if (err && err_cap) snprintf(err, err_cap, "%s", t_get.err);
        if (t_get.doc) yyjson_doc_free(t_get.doc);
        if (t_src.doc) yyjson_doc_free(t_src.doc);
        return t_get.st;
    }

    yyjson_val *recs[3] = {0};
    size_t nrecs = 0;
    uint64_t seen_ids[8] = {0}, seen_texts[8] = {0};
    size_t n_ids = 0, n_texts = 0;

    if (t_get.doc) {
        yyjson_val *r = yyjson_doc_get_root(t_get.doc);
        if (has_non_ws_s(fw_json_str(r, "lyricsfile")) ||
            has_non_ws_s(fw_json_str(r, "syncedLyrics")) ||
            has_non_ws_s(fw_json_str(r, "plainLyrics"))) {
            uint64_t id = 0; if (fw_json_u64(r, "id", &id)) seen_ids[n_ids++] = id;
            uint64_t th = lrclib_record_text_hash(r); if (th) seen_texts[n_texts++] = th;
            recs[nrecs++] = r;
        }
    }

    char *it_q = lrc_identity_title(q->title);
    char *wt = lrc_normalize_folded(it_q);
    char *wa = lrc_normalize_folded(q->artist);
    size_t palen = 0; const char *pap = lrc_primary_artist(q->artist, &palen);
    char *pa_str = fw_strndup(pap, palen);
    char *pa = lrc_normalize_folded(pa_str);
    free(it_q);

    if (t_src.doc) {
        filter_lrclib_matches(yyjson_doc_get_root(t_src.doc), wt, wa, pa,
                              q->has_duration_ms, target_secs, false, 3,
                              recs, &nrecs, seen_ids, &n_ids, seen_texts, &n_texts);
    }

    yyjson_doc *extra_docs[2] = {0};
    if (nrecs == 0) {
        char *base_t = lrc_strip_parens(q->title);
        char *clean_t = base_t ? fw_trim_inplace(base_t) : "";
        char *tcopy = fw_strdup(q->title); char *ttr = tcopy ? fw_trim_inplace(tcopy) : "";
        if (strcmp(pa_str, q->artist) != 0 || strcmp(clean_t, ttr) != 0) {
            const char *ks[2] = { "track_name", "artist_name" };
            const char *vs[2] = { clean_t, pa_str };
            char *u = lrc_url_with_query("https://lrclib.net/api/search", ks, vs, 2, false);
            bool nf = false;
            if (u && lrc_http_get_json(ctx->client, u, NULL, 0, "lrclib", ctx->cancel_flag, &extra_docs[0], &nf, NULL, 0) == FW_OK && extra_docs[0]) {
                char *ic = lrc_identity_title(clean_t);
                char *wt2 = lrc_normalize_folded(ic);
                free(ic);
                filter_lrclib_matches(yyjson_doc_get_root(extra_docs[0]), wt2, pa, "",
                                      q->has_duration_ms, target_secs, false, 2,
                                      recs, &nrecs, seen_ids, &n_ids, seen_texts, &n_texts);
                free(wt2);
            }
            free(u);
        }
        free(tcopy); free(base_t);
    }
    if (nrecs == 0) {
        char *base_t = lrc_strip_parens(q->title);
        char *clean_t = base_t ? fw_trim_inplace(base_t) : "";
        fw_buf qbuf; fw_buf_init(&qbuf);
        fw_buf_printf(&qbuf, "%s %s", clean_t, pa_str ? pa_str : "");
        const char *ks[1] = { "q" }; const char *vs[1] = { qbuf.data };
        char *u = lrc_url_with_query("https://lrclib.net/api/search", ks, vs, 1, false);
        fw_buf_free(&qbuf); free(base_t);
        bool nf = false;
        if (u && lrc_http_get_json(ctx->client, u, NULL, 0, "lrclib", ctx->cancel_flag, &extra_docs[1], &nf, NULL, 0) == FW_OK && extra_docs[1]) {
            filter_lrclib_matches(yyjson_doc_get_root(extra_docs[1]), wt, wa, pa,
                                  q->has_duration_ms, target_secs, true, 2,
                                  recs, &nrecs, seen_ids, &n_ids, seen_texts, &n_texts);
        }
        free(u);
    }

    for (size_t i = 0; i < nrecs; i++) lrclib_record_alts(recs[i], q, out);

    free(wt); free(wa); free(pa_str); free(pa);
    if (t_get.doc) yyjson_doc_free(t_get.doc);
    if (t_src.doc) yyjson_doc_free(t_src.doc);
    if (extra_docs[0]) yyjson_doc_free(extra_docs[0]);
    if (extra_docs[1]) yyjson_doc_free(extra_docs[1]);
    return FW_OK;
}
