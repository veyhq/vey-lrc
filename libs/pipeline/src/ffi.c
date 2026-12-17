#include "lrc_pipeline.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    void (*progress_cb)(const char *json, void *user);
    void *user;
} json_cb_wrap;

static void forward_progress_json(const lrc_response *partial, void *user) {
    json_cb_wrap *w = (json_cb_wrap *)user;
    if (!w || !w->progress_cb) return;
    char *js = lrc_response_to_json(partial, false);
    if (js) {
        w->progress_cb(js, w->user);
        free(js);
    }
}

typedef struct {
    void (*progress_cb)(size_t done, size_t total, const char *cand_json, void *user);
    void *user;
} cmp_cb_wrap;

static void forward_cmp_json(size_t done, size_t total, const lrc_url_candidate *c, void *user) {
    cmp_cb_wrap *w = (cmp_cb_wrap *)user;
    if (!w || !w->progress_cb) return;
    yyjson_mut_doc *doc = yyjson_mut_doc_new(NULL);
    yyjson_mut_val *o = yyjson_mut_obj(doc); yyjson_mut_doc_set_root(doc, o);
    yyjson_mut_obj_add_strcpy(doc, o, "videoId", c->video_id ? c->video_id : "");
    yyjson_mut_obj_add_strcpy(doc, o, "url", c->url ? c->url : "");
    if (c->title)  yyjson_mut_obj_add_strcpy(doc, o, "title", c->title);   else yyjson_mut_obj_add_null(doc, o, "title");
    if (c->artist) yyjson_mut_obj_add_strcpy(doc, o, "artist", c->artist); else yyjson_mut_obj_add_null(doc, o, "artist");
    yyjson_mut_obj_add_uint(doc, o, "lineCount", c->line_count);
    yyjson_mut_obj_add_uint(doc, o, "charCount", c->char_count);
    yyjson_mut_obj_add_uint(doc, o, "durationMs", c->duration_ms);
    if (c->error) yyjson_mut_obj_add_strcpy(doc, o, "error", c->error); else yyjson_mut_obj_add_null(doc, o, "error");
    char *js = yyjson_mut_write(doc, 0, NULL);
    yyjson_mut_doc_free(doc);
    if (js) {
        w->progress_cb(done, total, js, w->user);
        free(js);
    }
}

/* Public C ABI JSON surface consumed by Rust compat crate, Kotlin JNI, CLI, and svc-lyrics */
void *lrc_ffi_client_new(void) {
    return lrc_http_ctx_create();
}

void lrc_ffi_client_free(void *ctx) {
    lrc_http_ctx_destroy((lrc_http_ctx *)ctx);
}

void lrc_ffi_string_free(char *s) {
    free(s);
}

char *lrc_ffi_provider_catalog(void) {
    return lrc_provider_catalog_json();
}

char *lrc_ffi_normalize_lyrics_text(const char *text) {
    return lrc_normalize_lyrics_text(text ? text : "", text ? strlen(text) : 0);
}

char *lrc_ffi_validate_candidate(const char *ref_text, const char *cand_text) {
    lrc_validation_result vr;
    if (lrc_validate_lyrics_candidate(ref_text ? ref_text : "", ref_text ? strlen(ref_text) : 0,
                                      cand_text ? cand_text : "", cand_text ? strlen(cand_text) : 0, &vr) != FW_OK) {
        return NULL;
    }
    yyjson_mut_doc *doc = yyjson_mut_doc_new(NULL);
    yyjson_mut_val *o = yyjson_mut_obj(doc); yyjson_mut_doc_set_root(doc, o);
    yyjson_mut_obj_add_strcpy(doc, o, "normalizedReference", vr.normalized_reference ? vr.normalized_reference : "");
    yyjson_mut_obj_add_strcpy(doc, o, "normalizedCandidate", vr.normalized_candidate ? vr.normalized_candidate : "");
    yyjson_mut_obj_add_real(doc, o, "wordAccuracy", vr.word_accuracy);
    yyjson_mut_obj_add_real(doc, o, "sequenceSimilarity", vr.sequence_similarity);

    yyjson_mut_val *mw = yyjson_mut_arr(doc);
    for (size_t i = 0; i < vr.missing_count; i++) yyjson_mut_arr_add_strcpy(doc, mw, vr.missing_words[i]);
    yyjson_mut_obj_add_val(doc, o, "missingWords", mw);

    yyjson_mut_val *ew = yyjson_mut_arr(doc);
    for (size_t i = 0; i < vr.extra_count; i++) yyjson_mut_arr_add_strcpy(doc, ew, vr.extra_words[i]);
    yyjson_mut_obj_add_val(doc, o, "extraWords", ew);

    yyjson_mut_val *sw = yyjson_mut_arr(doc);
    for (size_t i = 0; i < vr.substituted_count; i++) {
        yyjson_mut_val *so = yyjson_mut_obj(doc);
        yyjson_mut_obj_add_strcpy(doc, so, "referenceWord", vr.substituted_words[i].reference_word);
        yyjson_mut_obj_add_strcpy(doc, so, "candidateWord", vr.substituted_words[i].candidate_word);
        yyjson_mut_arr_append(sw, so);
    }
    yyjson_mut_obj_add_val(doc, o, "substitutedWords", sw);
    yyjson_mut_obj_add_bool(doc, o, "accepted", vr.accepted);
    yyjson_mut_obj_add_strcpy(doc, o, "grade", lrc_grade_str(vr.grade));

    char *s = yyjson_mut_write(doc, 0, NULL);
    yyjson_mut_doc_free(doc);
    lrc_validation_result_free(&vr);
    return s;
}

char *lrc_ffi_parse_track_url(const char *url) {
    char *svc = NULL, *id = NULL;
    if (!lrc_parse_track_url(url, &svc, &id)) return NULL;
    yyjson_mut_doc *doc = yyjson_mut_doc_new(NULL);
    yyjson_mut_val *o = yyjson_mut_obj(doc); yyjson_mut_doc_set_root(doc, o);
    yyjson_mut_obj_add_strcpy(doc, o, "service", svc);
    yyjson_mut_obj_add_strcpy(doc, o, "id", id);
    char *s = yyjson_mut_write(doc, 0, NULL);
    yyjson_mut_doc_free(doc);
    free(svc); free(id);
    return s;
}

char *lrc_ffi_one(const char *provider, const char *raw, const char *title, const char *artist, const char *album) {
    lrc_alt_list list = {0};
    lrc_one(provider, raw, title, artist, album, &list);
    char *s = lrc_alt_list_to_json(&list, false);
    lrc_alt_list_free(&list);
    return s;
}

int lrc_ffi_resolve_context(void *ctx, const char *query_json, char **out_query_json, char **out_meta_json, char *err, size_t err_cap) {
    lrc_query q = {0};
    if (lrc_query_from_json(query_json, strlen(query_json), &q) != FW_OK) {
        if (err && err_cap) snprintf(err, err_cap, "invalid query json");
        return -1;
    }
    lrc_track_meta meta = {0};
    fw_status st = lrc_resolve_query_context((lrc_http_ctx *)ctx, &q, &meta, err, err_cap);
    if (st == FW_OK) {
        lrc_alt_list empty = {0};
        lrc_response resp;
        lrc_finalize_response(&q, &meta, &empty, NULL, 0, &resp);
        char *rj = lrc_response_to_json(&resp, false);
        yyjson_doc *d = rj ? yyjson_read(rj, strlen(rj), 0) : NULL;
        if (d) {
            yyjson_val *r = yyjson_doc_get_root(d);
            if (out_query_json) *out_query_json = yyjson_val_write(yyjson_obj_get(r, "query"), 0, NULL);
            if (out_meta_json)  *out_meta_json  = yyjson_val_write(yyjson_obj_get(r, "meta"), 0, NULL);
            yyjson_doc_free(d);
        }
        free(rj);
        lrc_response_free(&resp);
    }
    lrc_query_free(&q);
    lrc_track_meta_free(&meta);
    return (int)st;
}

int lrc_ffi_fetch_provider(void *ctx, const char *provider, const char *query_json, char **out_alts_json, char *err, size_t err_cap) {
    if (!ctx || !provider || !query_json || !out_alts_json) return -1;
    *out_alts_json = NULL;
    lrc_query q = {0};
    if (lrc_query_from_json(query_json, strlen(query_json), &q) != FW_OK) return -1;
    lrc_http_ctx *hc = (lrc_http_ctx *)ctx;
    lrc_alt_list list = {0};
    fw_status st = FW_ERR_INVALID;
    if      (strcmp(provider, "unison") == 0)        st = lrc_fetch_unison(hc, &q, &list, err, err_cap);
    else if (strcmp(provider, "binimum") == 0)       st = lrc_fetch_binimum(hc, &q, &list, err, err_cap);
    else if (strcmp(provider, "lrclib") == 0)        st = lrc_fetch_lrclib(hc, &q, &list, err, err_cap);
    else if (strcmp(provider, "qqmusic") == 0)       st = lrc_fetch_qqmusic(hc, &q, &list, err, err_cap);
    else if (strcmp(provider, "kugou") == 0)         st = lrc_fetch_kugou(hc, &q, &list, err, err_cap);
    else if (strcmp(provider, "youtube music") == 0) st = lrc_fetch_youtube_music(hc, &q, &list, err, err_cap);
    else if (strcmp(provider, "apple music") == 0)   st = lrc_fetch_apple_music(hc, &q, &list, err, err_cap);
    else if (strcmp(provider, "spotify") == 0)       st = lrc_fetch_spotify(hc, &q, &list, err, err_cap);
    else if (strcmp(provider, "deezer") == 0)        st = lrc_fetch_deezer(hc, &q, &list, err, err_cap);
    else if (strcmp(provider, "lyrics.ovh") == 0)    st = lrc_fetch_lyricsovh(hc, &q, &list, err, err_cap);
    else if (strcmp(provider, "azlyrics") == 0)      st = lrc_fetch_azlyrics(hc, &q, &list, err, err_cap);
    if (st == FW_OK) *out_alts_json = lrc_alt_list_to_json(&list, false);
    lrc_alt_list_free(&list);
    lrc_query_free(&q);
    return (int)st;
}

int lrc_ffi_resolve_lyrics(
    void *ctx, const char *query_json,
    void (*progress_cb)(const char *json, void *user), void *user,
    char **out_resp_json, char *err, size_t err_cap
) {
    if (!ctx || !query_json || !out_resp_json) return -1;
    *out_resp_json = NULL;
    lrc_query q = {0};
    if (lrc_query_from_json(query_json, strlen(query_json), &q) != FW_OK) {
        if (err && err_cap) snprintf(err, err_cap, "invalid query json");
        return -1;
    }
    lrc_response resp;
    json_cb_wrap wrap = { progress_cb, user };
    fw_status st = lrc_resolve_lyrics_streaming(
        (lrc_http_ctx *)ctx, &q,
        progress_cb ? forward_progress_json : NULL, &wrap,
        &resp, err, err_cap);
    if (st == FW_OK) {
        *out_resp_json = lrc_response_to_json(&resp, false);
        lrc_response_free(&resp);
    }
    lrc_query_free(&q);
    return (int)st;
}

char *lrc_ffi_compare_ytm(
    void *ctx, const char *const *ids, size_t id_count, const char *album,
    void (*progress_cb)(size_t done, size_t total, const char *cand_json, void *user), void *user
) {
    lrc_url_comparison cmp;
    cmp_cb_wrap wrap = { progress_cb, user };
    if (lrc_compare_youtube_music_urls(
            (lrc_http_ctx *)ctx, ids, id_count, album,
            progress_cb ? forward_cmp_json : NULL, &wrap, &cmp) != FW_OK) {
        return NULL;
    }
    char *s = lrc_url_comparison_to_json(&cmp, false);
    lrc_url_comparison_free(&cmp);
    return s;
}
