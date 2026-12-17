#ifndef LRC_PIPELINE_H
#define LRC_PIPELINE_H

#include "lrc_providers.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef struct lrc_url_candidate {
    char       *video_id;
    char       *url;
    char       *title;
    char       *artist;
    char       *text;
    size_t      line_count;
    size_t      char_count;
    uint64_t    duration_ms;
    bool        has_consensus_similarity;
    double      consensus_similarity;
    char       *error;
    lrc_alt_list alternatives;
} lrc_url_candidate;

typedef struct lrc_url_pairwise {
    char   *a;
    char   *b;
    double  word_accuracy;
    double  sequence_similarity;
} lrc_url_pairwise;

typedef struct lrc_url_comparison {
    char              *best_video_id;
    uint64_t           elapsed_ms;
    lrc_url_candidate *candidates;
    size_t             candidate_count;
    lrc_url_pairwise  *pairwise;
    size_t             pairwise_count;
} lrc_url_comparison;

void lrc_url_comparison_free(lrc_url_comparison *c);
char *lrc_url_comparison_to_json(const lrc_url_comparison *c, bool pretty);

typedef void (*lrc_compare_progress_fn)(size_t done, size_t total, const lrc_url_candidate *cand, void *user);
typedef void (*lrc_resolve_progress_fn)(const lrc_response *partial, void *user);

fw_status lrc_resolve_query_context(lrc_http_ctx *ctx, lrc_query *query, lrc_track_meta *meta, char *err, size_t err_cap);

fw_status lrc_compare_youtube_music_urls(
    lrc_http_ctx *ctx, const char *const *ids, size_t id_count, const char *album,
    lrc_compare_progress_fn on_progress, void *user, lrc_url_comparison *out);

fw_status lrc_resolve_uncached_streaming(
    lrc_http_ctx *ctx, const lrc_query *query,
    lrc_resolve_progress_fn on_progress, void *user,
    lrc_response *out, char *err, size_t err_cap);

fw_status lrc_resolve_lyrics_streaming(
    lrc_http_ctx *ctx, const lrc_query *query,
    lrc_resolve_progress_fn on_progress, void *user,
    lrc_response *out, char *err, size_t err_cap);

#ifdef __cplusplus
}
#endif

#endif /* LRC_PIPELINE_H */
