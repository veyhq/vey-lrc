#ifndef LRC_PROVIDERS_H
#define LRC_PROVIDERS_H

#include "lrc_core.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef struct lrc_http_ctx {
    fw_http_client      *client;      /* normal 8s budget */
    fw_http_client      *fast;        /* fast 3s probe budget */
    const fw_atomic_int *cancel_flag; /* optional external cancel */
} lrc_http_ctx;

/* Create/destroy default libcurl-backed http clients (8s normal, 3s fast) */
lrc_http_ctx *lrc_http_ctx_create(void);
void          lrc_http_ctx_destroy(lrc_http_ctx *ctx);

/* Common HTTP JSON / text helpers over vey_fw */
fw_status lrc_http_get_json(fw_http_client *hc, const char *url,
                            const fw_http_header *hdrs, size_t nhdrs,
                            const char *provider, const fw_atomic_int *cancel,
                            yyjson_doc **out_doc, bool *out_not_found, char *err_buf, size_t err_cap);

fw_status lrc_http_post_json(fw_http_client *hc, const char *url,
                             const fw_http_header *hdrs, size_t nhdrs,
                             const char *body, size_t body_len,
                             const char *provider, const fw_atomic_int *cancel,
                             yyjson_doc **out_doc, bool *out_not_found, char *err_buf, size_t err_cap);

fw_status lrc_http_get_text(fw_http_client *hc, const char *url,
                            const fw_http_header *hdrs, size_t nhdrs,
                            const char *provider, size_t max_bytes,
                            const fw_atomic_int *cancel,
                            fw_buf *out_body, int *out_http_code, char *err_buf, size_t err_cap);

/* Build URL query strings safely */
char *lrc_url_with_query(const char *base, const char *const *keys, const char *const *vals, size_t count, bool space_as_plus);
char *lrc_encode_path_seg(const char *s);

/* Individual modular provider & helper libraries */
fw_status lrc_resolve_binilink(lrc_http_ctx *ctx, const char *service, const char *id, char **out_json, char *err, size_t err_cap);
fw_status lrc_isrc_binilink(lrc_http_ctx *ctx, const char *isrc, char **out_json, char *err, size_t err_cap);

fw_status lrc_fetch_lyricsovh(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap);
fw_status lrc_fetch_spotify(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap);
fw_status lrc_fetch_apple_music(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap);
fw_status lrc_fetch_deezer(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap);
fw_status lrc_fetch_lrclib(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap);
fw_status lrc_fetch_unison(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap);
fw_status lrc_fetch_binimum(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap);
fw_status lrc_fetch_youtube_music(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap);
fw_status lrc_fetch_kugou(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap);
fw_status lrc_fetch_qqmusic(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap);
fw_status lrc_fetch_azlyrics(lrc_http_ctx *ctx, const lrc_query *q, lrc_alt_list *out, char *err, size_t err_cap);

/* YouTube Music oEmbed / search / consensus utilities (used by lrc-context & pipeline) */
fw_status lrc_ytm_search_ids(lrc_http_ctx *ctx, const char *title, const char *artist, size_t limit, char ***out_ids, size_t *out_count);
fw_status lrc_ytm_oembed_meta(lrc_http_ctx *ctx, const char *video_id, char **out_title, char **out_artist);
char     *lrc_clean_yt_oembed_title(const char *raw_title, const char *artist);

/* Shared AMLL community TTML fetcher */
char *lrc_fetch_amll_ttml(lrc_http_ctx *ctx, const char *folder, const char *id);

#ifdef __cplusplus
}
#endif

#endif /* LRC_PROVIDERS_H */
