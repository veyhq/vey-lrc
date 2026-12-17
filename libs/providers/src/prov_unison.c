#include "lrc_providers.h"
#include <ctype.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static bool has_non_ws_str(const char *s) {
    if (!s) return false;
    while (*s) { if (!isspace((unsigned char)*s)) return true; s++; }
    return false;
}

static uint8_t unison_confidence(yyjson_val *data, const lrc_query *q) {
    uint8_t id_bonus = 0;
    const char *vid = fw_json_str(data, "videoId");
    const char *isrc = fw_json_str(data, "isrc");
    if (q->video_id && vid && strcmp(q->video_id, vid) == 0) id_bonus = 30;
    else if (q->isrc && isrc && fw_strcasecmp(q->isrc, isrc) == 0) id_bonus = 25;

    char *title = lrc_normalize(fw_json_str(data, "song"));
    char *artist = lrc_normalize(fw_json_str(data, "artist"));
    char *wt = lrc_normalize(q->title);
    char *wa = lrc_normalize(q->artist);

    uint8_t ts = 0;
    if (wt && wt[0] && title) {
        if (strcmp(title, wt) == 0) ts = 3;
        else if (strstr(title, wt) || strstr(wt, title)) ts = 1;
    }
    uint8_t as = 0;
    if (wa && wa[0] && artist) {
        if (strcmp(artist, wa) == 0) as = 3;
        else if (strstr(artist, wa) || strstr(wa, artist)) as = 1;
    }
    free(title); free(artist); free(wt); free(wa);

    double raw_match = 0.0;
    fw_json_f64(data, "matchScore", &raw_match);
    if (raw_match < 0.0) raw_match = 0.0;
    double scaled = (raw_match <= 1.0) ? (raw_match * 100.0) : raw_match;
    if (scaled > 100.0) scaled = 100.0;
    uint8_t pscore = (uint8_t)(scaled + 0.5);
    uint16_t tot = (uint16_t)id_bonus + (uint16_t)ts * 20u + (uint16_t)as * 20u + (uint16_t)(pscore / 2u);
    return tot > 100u ? 100u : (uint8_t)tot;
}

static void build_unison_alts(yyjson_val *data, const lrc_query *q, const char *fallback_vid, yyjson_val *search_meta, lrc_alt_list *out) {
    if (!data || !yyjson_is_obj(data)) return;
    bool hidden = false;
    if (fw_json_bool(data, "hidden", &hidden) && hidden) return;
    const char *raw = fw_json_str(data, "lyrics");
    if (!raw || !raw[0]) return;

    const char *vid = fw_json_str(data, "videoId");
    if (!vid || !vid[0]) vid = fallback_vid;
    if (!vid || !vid[0]) vid = q->video_id;

    yyjson_mut_doc *mdoc = yyjson_mut_doc_new(NULL);
    yyjson_mut_val *mdata = yyjson_val_mut_copy(mdoc, data);
    if (search_meta && yyjson_is_obj(search_meta)) {
        yyjson_obj_iter it = yyjson_obj_iter_with(search_meta);
        yyjson_val *k;
        while ((k = yyjson_obj_iter_next(&it)) != NULL) {
            const char *ks = yyjson_get_str(k);
            if (ks && !yyjson_mut_obj_get(mdata, ks)) {
                yyjson_mut_obj_add(mdata, yyjson_mut_strcpy(mdoc, ks), yyjson_val_mut_copy(mdoc, yyjson_obj_iter_get_val(k)));
            }
        }
    }
    char *mstr = yyjson_mut_write(mdoc, 0, NULL);
    yyjson_mut_doc_free(mdoc);
    yyjson_doc *merged_doc = mstr ? yyjson_read(mstr, strlen(mstr), 0) : NULL;
    free(mstr);
    yyjson_val *md = merged_doc ? yyjson_doc_get_root(merged_doc) : data;

    uint8_t conf = unison_confidence(md, q);
    const char *song = fw_json_str(md, "song");
    const char *art  = fw_json_str(md, "artist");
    const char *alb  = fw_json_str(md, "album");
    if (!song && q->title && q->title[0]) song = q->title;
    if (!art  && q->artist && q->artist[0]) art = q->artist;
    if (!alb) alb = q->album;

    size_t before = out->count;
    lrc_one("unison", raw, song, art, alb, out);

    static const char *COPY_KEYS[] = {
        "id","videoId","isrc","song","artist","album","duration","variant",
        "userVote","score","effectiveScore","voteCount","confidence","language","matchScore","submitter"
    };
    for (size_t i = before; i < out->count; i++) {
        lrc_alt *a = &out->items[i];
        lrc_alt_meta_set_u64(a, "match_confidence", conf);
        if (vid && vid[0]) {
            char url[256];
            snprintf(url, sizeof(url), "https://unison.betterlyrics.org/lyrics?v=%s", vid);
            free(a->source_url);
            a->source_url = fw_strdup(url);
        }
        for (size_t k = 0; k < sizeof(COPY_KEYS) / sizeof(COPY_KEYS[0]); k++) {
            yyjson_val *v = yyjson_obj_get(md, COPY_KEYS[k]);
            if (v) {
                char *vs = yyjson_val_write(v, 0, NULL);
                if (vs) { lrc_alt_meta_set_raw_json(a, COPY_KEYS[k], vs); free(vs); }
            }
        }
        a->priority = lrc_compute_priority(a);
    }
    if (merged_doc) yyjson_doc_free(merged_doc);
}

static fw_status fetch_unison_variants(lrc_http_ctx *ctx, const char *vid, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap) {
    char url[256];
    snprintf(url, sizeof(url), "https://unison.betterlyrics.org/lyrics/variants/%s?limit=50", vid);
    yyjson_doc *doc = NULL;
    bool nf = false;
    fw_status st = lrc_http_get_json(ctx->client, url, NULL, 0, "unison", ctx->cancel_flag, &doc, &nf, err, err_cap);
    if (st != FW_OK || nf || !doc) { if (doc) yyjson_doc_free(doc); return st; }
    yyjson_val *arr = yyjson_obj_get(yyjson_doc_get_root(doc), "data");
    if (arr && yyjson_is_arr(arr)) {
        size_t idx, max; yyjson_val *it;
        yyjson_arr_foreach(arr, idx, max, it) {
            if (idx >= 50) break;
            build_unison_alts(it, q, vid, NULL, out);
        }
    }
    yyjson_doc_free(doc);
    return FW_OK;
}

static int cmp_unison_rank(const void *pa, const void *pb) {
    const lrc_alt *a = (const lrc_alt *)pa;
    const lrc_alt *b = (const lrc_alt *)pb;
    uint64_t sa = 0, sb = 0;
    lrc_alt_meta_get_u64(a, "match_confidence", &sa);
    lrc_alt_meta_get_u64(b, "match_confidence", &sb);
    int64_t va = 0, vb = 0;
    if (!lrc_alt_meta_get_i64(a, "userVote", &va)) lrc_alt_meta_get_i64(a, "effectiveScore", &va);
    if (!lrc_alt_meta_get_i64(b, "userVote", &vb)) lrc_alt_meta_get_i64(b, "effectiveScore", &vb);
    uint64_t ka = sa * 1000000ULL + (uint64_t)(va + 1000000LL);
    uint64_t kb = sb * 1000000ULL + (uint64_t)(vb + 1000000LL);
    if (kb != ka) return (kb > ka) ? 1 : -1;
    uint8_t ra = lrc_sync_rank(a->sync_type), rb = lrc_sync_rank(b->sync_type);
    return (ra < rb) ? -1 : (ra > rb ? 1 : 0);
}

typedef struct unison_hit_task {
    lrc_http_ctx    *ctx;
    const lrc_query *q;
    char            *vid;
    char            *hit_json;
    lrc_alt_list     out;
} unison_hit_task;

static int unison_hit_worker(void *arg) {
    unison_hit_task *t = (unison_hit_task *)arg;
    const char *keys[] = { "v" };
    const char *vals[] = { t->vid };
    char *url = lrc_url_with_query("https://unison.betterlyrics.org/lyrics", keys, vals, 1, false);
    yyjson_doc *doc = NULL; bool nf = false;
    if (url && lrc_http_get_json(t->ctx->client, url, NULL, 0, "unison", t->ctx->cancel_flag, &doc, &nf, NULL, 0) == FW_OK && !nf && doc) {
        yyjson_val *data = yyjson_obj_get(yyjson_doc_get_root(doc), "data");
        if (data && yyjson_is_obj(data)) {
            yyjson_doc *hdoc = t->hit_json ? yyjson_read(t->hit_json, strlen(t->hit_json), 0) : NULL;
            build_unison_alts(data, t->q, t->vid, hdoc ? yyjson_doc_get_root(hdoc) : NULL, &t->out);
            if (hdoc) yyjson_doc_free(hdoc);
        }
        yyjson_doc_free(doc);
    }
    free(url);
    return 0;
}

fw_status lrc_fetch_unison(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap) {
    if (!ctx || !q || !out) return FW_ERR_INVALID;
    lrc_alt_list cands = {0};

    if (q->video_id && q->video_id[0]) {
        fw_status st = fetch_unison_variants(ctx, q->video_id, q, &cands, err, err_cap);
        if (st != FW_OK) { lrc_alt_list_free(&cands); return st; }
        if (cands.count == 0) {
            const char *ks[] = { "v" }; const char *vs[] = { q->video_id };
            char *u = lrc_url_with_query("https://unison.betterlyrics.org/lyrics", ks, vs, 1, false);
            yyjson_doc *d = NULL; bool nf = false;
            st = lrc_http_get_json(ctx->client, u, NULL, 0, "unison", ctx->cancel_flag, &d, &nf, err, err_cap);
            free(u);
            if (st != FW_OK) { lrc_alt_list_free(&cands); return st; }
            if (d) { build_unison_alts(yyjson_obj_get(yyjson_doc_get_root(d), "data"), q, q->video_id, NULL, &cands); yyjson_doc_free(d); }
        }
    }
    if (cands.count == 0 && lrc_valid_isrc(q->isrc)) {
        const char *ks[] = { "isrc" }; const char *vs[] = { q->isrc };
        char *u = lrc_url_with_query("https://unison.betterlyrics.org/lyrics", ks, vs, 1, false);
        yyjson_doc *d = NULL; bool nf = false;
        fw_status st = lrc_http_get_json(ctx->client, u, NULL, 0, "unison", ctx->cancel_flag, &d, &nf, err, err_cap);
        free(u);
        if (st != FW_OK) { lrc_alt_list_free(&cands); return st; }
        if (d) {
            yyjson_val *data = yyjson_obj_get(yyjson_doc_get_root(d), "data");
            const char *vid = fw_json_str(data, "videoId");
            if (vid && vid[0]) fetch_unison_variants(ctx, vid, q, &cands, NULL, 0);
            if (cands.count == 0 && data && yyjson_is_obj(data)) build_unison_alts(data, q, NULL, NULL, &cands);
            yyjson_doc_free(d);
        }
    }
    if (cands.count == 0 && q->spotify_id && q->spotify_id[0]) {
        const char *ks[] = { "spotify" }; const char *vs[] = { q->spotify_id };
        char *u = lrc_url_with_query("https://unison.betterlyrics.org/lyrics", ks, vs, 1, false);
        yyjson_doc *d = NULL; bool nf = false;
        fw_status st = lrc_http_get_json(ctx->client, u, NULL, 0, "unison", ctx->cancel_flag, &d, &nf, err, err_cap);
        free(u);
        if (st != FW_OK) { lrc_alt_list_free(&cands); return st; }
        if (d) {
            yyjson_val *data = yyjson_obj_get(yyjson_doc_get_root(d), "data");
            const char *vid = fw_json_str(data, "videoId");
            if (vid && vid[0]) fetch_unison_variants(ctx, vid, q, &cands, NULL, 0);
            if (cands.count == 0 && data && yyjson_is_obj(data)) build_unison_alts(data, q, NULL, NULL, &cands);
            yyjson_doc_free(d);
        }
    }
    if (cands.count == 0 && has_non_ws_str(q->title) && has_non_ws_str(q->artist)) {
        const char *ks[4] = { "song", "artist", "album", "duration" };
        const char *vs[4] = { q->title, q->artist, NULL, NULL };
        char dbuf[32];
        size_t n = 2;
        if (has_non_ws_str(q->album)) { ks[n] = "album"; vs[n] = q->album; n++; }
        if (q->has_duration_ms) {
            snprintf(dbuf, sizeof(dbuf), "%llu", (unsigned long long)((q->duration_ms + 500ULL) / 1000ULL));
            ks[n] = "duration"; vs[n] = dbuf; n++;
        }
        char *u = lrc_url_with_query("https://unison.betterlyrics.org/lyrics", ks, vs, n, false);
        yyjson_doc *d = NULL; bool nf = false;
        fw_status st = lrc_http_get_json(ctx->client, u, NULL, 0, "unison", ctx->cancel_flag, &d, &nf, err, err_cap);
        free(u);
        if (st != FW_OK) { lrc_alt_list_free(&cands); return st; }
        if (d) {
            yyjson_val *data = yyjson_obj_get(yyjson_doc_get_root(d), "data");
            const char *vid = fw_json_str(data, "videoId");
            if (vid && vid[0]) fetch_unison_variants(ctx, vid, q, &cands, NULL, 0);
            if (cands.count == 0 && data && yyjson_is_obj(data)) build_unison_alts(data, q, NULL, NULL, &cands);
            yyjson_doc_free(d);
        }
    }
    if (cands.count == 0 && (has_non_ws_str(q->title) || has_non_ws_str(q->artist))) {
        fw_buf kw; fw_buf_init(&kw);
        fw_buf_printf(&kw, "%s %s", q->title ? q->title : "", q->artist ? q->artist : "");
        char *trimmed = fw_trim_inplace(kw.data ? kw.data : "");
        const char *ks[] = { "q" }; const char *vs[] = { trimmed };
        char *u = lrc_url_with_query("https://unison.betterlyrics.org/lyrics/search", ks, vs, 1, false);
        fw_buf_free(&kw);
        yyjson_doc *found = NULL; bool nf = false;
        fw_status st = lrc_http_get_json(ctx->client, u, NULL, 0, "unison", ctx->cancel_flag, &found, &nf, err, err_cap);
        free(u);
        if (st != FW_OK) { lrc_alt_list_free(&cands); return st; }
        if (found) {
            yyjson_val *arr = yyjson_obj_get(yyjson_doc_get_root(found), "data");
            unison_hit_task tasks[5];
            fw_thread ths[5];
            size_t nt = 0;
            if (arr && yyjson_is_arr(arr)) {
                size_t idx, max; yyjson_val *hit;
                yyjson_arr_foreach(arr, idx, max, hit) {
                    if (nt >= 5) break;
                    const char *vid = fw_json_str(hit, "videoId");
                    if (!vid || !vid[0]) continue;
                    memset(&tasks[nt], 0, sizeof(tasks[nt]));
                    tasks[nt].ctx = ctx;
                    tasks[nt].q = q;
                    tasks[nt].vid = fw_strdup(vid);
                    tasks[nt].hit_json = yyjson_val_write(hit, 0, NULL);
                    if (fw_thread_start(&ths[nt], unison_hit_worker, &tasks[nt]) == FW_OK) nt++;
                    else { free(tasks[nt].vid); free(tasks[nt].hit_json); }
                }
            }
            for (size_t i = 0; i < nt; i++) {
                fw_thread_join(&ths[i]);
                for (size_t j = 0; j < tasks[i].out.count; j++) {
                    uint64_t conf = 0;
                    lrc_alt_meta_get_u64(&tasks[i].out.items[j], "match_confidence", &conf);
                    if (conf >= 25) lrc_alt_list_push(&cands, &tasks[i].out.items[j]);
                    else lrc_alt_free(&tasks[i].out.items[j]);
                }
                free(tasks[i].out.items);
                free(tasks[i].vid);
                free(tasks[i].hit_json);
            }
            yyjson_doc_free(found);
        }
    }

    if (cands.count > 1) qsort(cands.items, cands.count, sizeof(lrc_alt), cmp_unison_rank);

    uint64_t seen_hashes[3] = {0};
    size_t kept_n = 0;
    for (size_t i = 0; i < cands.count; i++) {
        if (kept_n >= 3) { lrc_alt_free(&cands.items[i]); continue; }
        char *plain = cands.items[i].has_lyrics ? lrc_parsed_plain_text(&cands.items[i].lyrics) : fw_strdup("");
        char *norm  = lrc_normalize_lyrics_text(plain ? plain : "", plain ? strlen(plain) : 0);
        uint64_t h  = fw_fnv1a64(norm ? norm : "", norm ? strlen(norm) : 0);
        free(plain); free(norm);
        bool dup = false;
        for (size_t k = 0; k < kept_n; k++) if (seen_hashes[k] == h) { dup = true; break; }
        if (dup) { lrc_alt_free(&cands.items[i]); continue; }
        seen_hashes[kept_n++] = h;
        lrc_alt_list_push(out, &cands.items[i]);
    }
    free(cands.items);
    return FW_OK;
}
