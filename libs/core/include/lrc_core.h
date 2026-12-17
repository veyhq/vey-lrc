#ifndef LRC_CORE_H
#define LRC_CORE_H

#include "lrc_formats.h"
#include "lrc_validate.h"
#include "vey_fw_json.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef struct lrc_query {
    char    *title;
    char    *artist;
    char    *album;
    bool     has_duration_ms;
    uint64_t duration_ms;
    char    *video_id;
    char    *isrc;
    char    *spotify_id;
    char    *apple_music_id;
    char    *track_url;
    bool     full;
} lrc_query;

typedef struct lrc_kv_str {
    char *key;
    char *val;
} lrc_kv_str;

typedef struct lrc_track_meta {
    char      *title;
    char      *artist;
    char     **artists;
    size_t     artist_count;
    char      *album;
    bool       has_duration_ms;
    uint64_t   duration_ms;
    char      *isrc;
    char      *upc;
    char      *release_date;
    char      *language;
    char     **genres;
    size_t     genre_count;
    char     **songwriters;
    size_t     songwriter_count;
    bool       has_explicit;
    bool       explicit_flag;
    bool       has_bpm;
    double     bpm;
    char      *musical_key;
    bool       has_track_number;
    uint64_t   track_number;
    bool       has_disc_number;
    uint64_t   disc_number;
    char      *artwork_url;
    char      *preview_url;
    char      *copyright;
    lrc_kv_str *ids;
    size_t     id_count;
    lrc_kv_str *links;
    size_t     link_count;
} lrc_track_meta;

typedef struct lrc_alt {
    char       *provider;
    char       *source_url;
    char       *attribution;
    char       *license;
    char       *sync_type;
    uint32_t    priority;
    char       *format;
    char       *ttml;
    bool        has_lyrics;
    lrc_parsed  lyrics;
    char       *raw;
    char       *metadata_json; /* serialized JSON object of BTreeMap<String, Value> */
} lrc_alt;

typedef struct lrc_alt_list {
    lrc_alt *items;
    size_t   count;
} lrc_alt_list;

typedef struct lrc_priority_entry {
    char    *provider;
    char    *sync_type;
    uint32_t priority;
} lrc_priority_entry;

typedef struct lrc_provider_error {
    char *provider;
    char *message;
} lrc_provider_error;

typedef struct lrc_provider_group {
    char    *provider;
    lrc_alt *items;
    size_t   count;
} lrc_provider_group;

typedef struct lrc_response {
    lrc_query           query;
    lrc_track_meta      meta;
    lrc_priority_entry *priority_order;
    size_t              priority_count;
    lrc_provider_group *providers;
    size_t              provider_count;
    lrc_provider_error *errors;
    size_t              error_count;
} lrc_response;

/* Lifecycle */
void lrc_query_free(lrc_query *q);
bool lrc_query_clone(const lrc_query *src, lrc_query *dst);
void lrc_track_meta_free(lrc_track_meta *m);
void lrc_alt_free(lrc_alt *a);
bool lrc_alt_clone(const lrc_alt *src, lrc_alt *dst);
void lrc_alt_list_free(lrc_alt_list *list);
bool lrc_alt_list_push(lrc_alt_list *list, lrc_alt *move_item);
void lrc_response_free(lrc_response *r);

/* Metadata JSON object helpers on lrc_alt */
bool        lrc_alt_meta_set_str(lrc_alt *a, const char *key, const char *val);
bool        lrc_alt_meta_set_u64(lrc_alt *a, const char *key, uint64_t val);
bool        lrc_alt_meta_set_i64(lrc_alt *a, const char *key, int64_t val);
bool        lrc_alt_meta_set_f64(lrc_alt *a, const char *key, double val);
bool        lrc_alt_meta_set_bool(lrc_alt *a, const char *key, bool val);
bool        lrc_alt_meta_set_raw_json(lrc_alt *a, const char *key, const char *json_val);
bool        lrc_alt_meta_set_if_missing_raw(lrc_alt *a, const char *key, const char *json_val);
const char *lrc_alt_meta_get_str(const lrc_alt *a, const char *key, char *buf, size_t cap);
bool        lrc_alt_meta_get_i64(const lrc_alt *a, const char *key, int64_t *out);
bool        lrc_alt_meta_get_u64(const lrc_alt *a, const char *key, uint64_t *out);

/* String / track utilities */
bool        lrc_valid_isrc(const char *s);
bool        lrc_valid_video_id(const char *s);
bool        lrc_is_safe_https_url(const char *url);
char       *lrc_strip_parens(const char *s);
char       *lrc_normalize(const char *s);
char       *lrc_normalize_folded(const char *s);
const char *lrc_primary_artist(const char *artist, size_t *out_len);
char       *lrc_identity_title(const char *title);
bool        lrc_parse_track_url(const char *url, char **out_service, char **out_id);
bool        lrc_track_meta_push_unique(char ***arr, size_t *count, const char *val);
void        lrc_track_meta_set_kv(lrc_kv_str **arr, size_t *count, const char *k, const char *v, bool overwrite);

/* Catalog / priority / dedup / candidate validation */
const char *lrc_license_for(const char *provider);
const char *lrc_provider_url(const char *provider);
uint32_t    lrc_provider_priority_base(const char *provider);
uint8_t     lrc_sync_rank(const char *sync_type);
uint32_t    lrc_compute_priority(const lrc_alt *item);
char       *lrc_provider_catalog_json(void);

bool        lrc_one(const char *provider, const char *raw, const char *title, const char *artist, const char *album, lrc_alt_list *out);
void        lrc_deduplicate(lrc_alt_list *alts, bool full);
void        lrc_apply_candidate_validation(lrc_alt_list *alts, const lrc_query *q, const lrc_track_meta *m);
void        lrc_finalize_response(const lrc_query *q, const lrc_track_meta *m, lrc_alt_list *alts, const lrc_provider_error *errs, size_t err_count, lrc_response *out);

/* Serde-compatible JSON serialization */
fw_status   lrc_query_from_json(const char *json, size_t len, lrc_query *out);
char       *lrc_response_to_json(const lrc_response *r, bool pretty);
char       *lrc_alt_list_to_json(const lrc_alt_list *list, bool pretty);

#ifdef __cplusplus
}
#endif

#endif /* LRC_CORE_H */
