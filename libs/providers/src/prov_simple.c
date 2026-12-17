#include "lrc_providers.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* --------------------------------------------------------------- BiniLink */
fw_status lrc_resolve_binilink(lrc_http_ctx *ctx, const char *service, const char *id, char **out_json, char *err, size_t err_cap) {
    if (!ctx || !service || !id || !out_json) return FW_ERR_INVALID;
    *out_json = NULL;
    static const char *SVCS[] = { "spotify", "apple_music", "tidal", "deezer", "soundcloud", "amazon_music" };
    bool ok = false;
    for (size_t i = 0; i < sizeof(SVCS) / sizeof(SVCS[0]); i++) {
        if (strcmp(service, SVCS[i]) == 0) { ok = true; break; }
    }
    if (!ok) {
        if (err && err_cap) snprintf(err, err_cap, "unsupported BiniLink service");
        return FW_ERR_INVALID;
    }
    char url[512];
    snprintf(url, sizeof(url), "https://link.binimum.org/api/v1/resolve/%s/%s", service, id);
    yyjson_doc *doc = NULL;
    bool nf = false;
    fw_status st = lrc_http_get_json(ctx->client, url, NULL, 0, "binilink", ctx->cancel_flag, &doc, &nf, err, err_cap);
    if (st != FW_OK) return st;
    if (nf || !doc || yyjson_is_null(yyjson_doc_get_root(doc))) {
        if (doc) yyjson_doc_free(doc);
        if (err && err_cap) snprintf(err, err_cap, "track not found");
        return FW_ERR_NOT_FOUND;
    }
    *out_json = yyjson_write(doc, 0, NULL);
    yyjson_doc_free(doc);
    return *out_json ? FW_OK : FW_ERR_OOM;
}

fw_status lrc_isrc_binilink(lrc_http_ctx *ctx, const char *isrc, char **out_json, char *err, size_t err_cap) {
    if (!ctx || !isrc || !out_json) return FW_ERR_INVALID;
    *out_json = NULL;
    if (!lrc_valid_isrc(isrc)) {
        if (err && err_cap) snprintf(err, err_cap, "invalid ISRC");
        return FW_ERR_INVALID;
    }
    char url[256];
    snprintf(url, sizeof(url), "https://link.binimum.org/api/v1/isrc/%s", isrc);
    yyjson_doc *doc = NULL;
    bool nf = false;
    fw_status st = lrc_http_get_json(ctx->client, url, NULL, 0, "binilink", ctx->cancel_flag, &doc, &nf, err, err_cap);
    if (st != FW_OK) return st;
    if (nf || !doc || yyjson_is_null(yyjson_doc_get_root(doc))) {
        if (doc) yyjson_doc_free(doc);
        if (err && err_cap) snprintf(err, err_cap, "ISRC not found");
        return FW_ERR_NOT_FOUND;
    }
    *out_json = yyjson_write(doc, 0, NULL);
    yyjson_doc_free(doc);
    return *out_json ? FW_OK : FW_ERR_OOM;
}

/* --------------------------------------------------------------- Lyrics.ovh */
fw_status lrc_fetch_lyricsovh(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap) {
    if (!ctx || !q || !out) return FW_ERR_INVALID;
    if (!q->title || !q->artist) return FW_OK;
    char *tcopy = lrc_strip_parens(q->title);
    char *title = tcopy ? fw_trim_inplace(tcopy) : "";
    size_t alen = 0;
    const char *aptr = lrc_primary_artist(q->artist, &alen);
    char *artist = fw_strndup(aptr, alen);
    if (!title[0] || !artist || !artist[0]) {
        free(tcopy); free(artist); return FW_OK;
    }
    char *ea = lrc_encode_path_seg(artist);
    char *et = lrc_encode_path_seg(title);
    fw_buf url; fw_buf_init(&url);
    fw_buf_printf(&url, "https://api.lyrics.ovh/v1/%s/%s", ea ? ea : "", et ? et : "");
    free(tcopy); free(artist); free(ea); free(et);

    yyjson_doc *doc = NULL;
    bool nf = false;
    fw_status st = lrc_http_get_json(ctx->client, url.data, NULL, 0, "lyrics.ovh", ctx->cancel_flag, &doc, &nf, err, err_cap);
    if (st != FW_OK || nf || !doc) {
        fw_buf_free(&url);
        if (doc) yyjson_doc_free(doc);
        return (st == FW_OK) ? FW_OK : st;
    }
    const char *raw = fw_json_str(yyjson_doc_get_root(doc), "lyrics");
    if (raw) {
        char *raw_chk = fw_strdup(raw);
        if (raw_chk && fw_trim_inplace(raw_chk)[0]) {
            size_t before = out->count;
            lrc_one("lyrics.ovh", raw, q->title, q->artist, q->album, out);
            for (size_t i = before; i < out->count; i++) {
                free(out->items[i].source_url);
                out->items[i].source_url = fw_strdup(url.data);
            }
        }
        free(raw_chk);
    }
    yyjson_doc_free(doc);
    fw_buf_free(&url);
    return FW_OK;
}

/* --------------------------------------------------------------- Spotify (AMLL CC0) */
fw_status lrc_fetch_spotify(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap) {
    (void)err; (void)err_cap;
    if (!ctx || !q || !out || !q->spotify_id) return FW_OK;
    if (strlen(q->spotify_id) != 22) return FW_OK;
    for (int i = 0; i < 22; i++) {
        char c = q->spotify_id[i];
        if (!((c >= '0' && c <= '9') || (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z'))) return FW_OK;
    }
    char *ttml = lrc_fetch_amll_ttml(ctx, "spotify-lyrics", q->spotify_id);
    if (!ttml) return FW_OK;

    size_t before = out->count;
    lrc_one("spotify", ttml, q->title, q->artist, q->album, out);
    free(ttml);
    for (size_t i = before; i < out->count; i++) {
        char url[128];
        snprintf(url, sizeof(url), "https://open.spotify.com/track/%s", q->spotify_id);
        free(out->items[i].source_url);
        out->items[i].source_url = fw_strdup(url);
        lrc_alt_meta_set_str(&out->items[i], "spotify_id", q->spotify_id);
        lrc_alt_meta_set_str(&out->items[i], "aggregator", "amll-ttml-db");
    }
    return FW_OK;
}
