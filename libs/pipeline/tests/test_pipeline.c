#include "lrc_pipeline.h"
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHK(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #cond); \
        return 1; \
    } \
} while (0)

static fw_status mock_pipeline_transport(void *user, const fw_http_request *req, fw_http_response *resp,
                                         fw_http_chunk_fn stream_cb, void *stream_user) {
    (void)user; (void)stream_cb; (void)stream_user;
    resp->http_code = 200;
    resp->status = FW_OK;
    if (strstr(req->url, "music.youtube.com/youtubei/v1/next")) {
        fw_buf_puts(&resp->body,
            "{\"contents\":{\"singleColumnMusicWatchNextResultsRenderer\":{\"tabbedRenderer\":"
            "{\"watchNextTabbedResultsRenderer\":{\"tabs\":[{\"tabRenderer\":{\"title\":\"Lyrics\","
            "\"endpoint\":{\"browseEndpoint\":{\"browseId\":\"MPLYt_1\"}}}}]}}}}}");
    } else if (strstr(req->url, "music.youtube.com/youtubei/v1/browse")) {
        fw_buf_puts(&resp->body,
            "{\"contents\":{\"sectionListRenderer\":{\"contents\":[{\"musicDescriptionShelfRenderer\":"
            "{\"description\":{\"runs\":[{\"text\":\"Hello world\\nSecond line\\nThird line\\nFourth line\"}]}}}]}}}");
    } else if (strstr(req->url, "lrclib.net/api/get")) {
        fw_buf_puts(&resp->body,
            "{\"id\":101,\"trackName\":\"Song\",\"artistName\":\"Artist\","
            "\"syncedLyrics\":\"[00:01.00]Hello world\\n[00:02.00]Second line\\n[00:03.00]Third line\\n[00:04.00]Fourth line\"}");
    } else if (strstr(req->url, "unison.betterlyrics.org/lyrics")) {
        fw_buf_puts(&resp->body,
            "{\"data\":{\"videoId\":\"4NRXx6U8ABQ\",\"song\":\"Song\",\"artist\":\"Artist\","
            "\"lyrics\":\"[00:01.00]Wrong lyrics completely different words\"}}");
    } else {
        resp->http_code = 404;
    }
    return FW_OK;
}

static int g_progress_hits = 0;
static void on_prog(const lrc_response *partial, void *user) {
    (void)partial; (void)user;
    g_progress_hits++;
}

int main(void) {
    fw_http_config cfg = { 4000, 2000, 2*1024*1024, NULL, mock_pipeline_transport, NULL };
    lrc_http_ctx ctx = { fw_http_create(&cfg), fw_http_create(&cfg), NULL };

    lrc_query q = {0};
    q.title = fw_strdup("Song");
    q.artist = fw_strdup("Artist");
    q.video_id = fw_strdup("4NRXx6U8ABQ");
    q.full = true;

    lrc_response resp;
    char err[256] = {0};
    CHK(lrc_resolve_lyrics_streaming(&ctx, &q, on_prog, NULL, &resp, err, sizeof(err)) == FW_OK);
    CHK(g_progress_hits > 0);

    /* Unison's mismatched text must be rejected against YouTube Music ground truth, while LRCLib passes! */
    bool has_yt = false, has_lrclib = false, has_unison = false;
    for (size_t i = 0; i < resp.provider_count; i++) {
        if (strcmp(resp.providers[i].provider, "youtube music") == 0) has_yt = true;
        if (strcmp(resp.providers[i].provider, "lrclib") == 0)        has_lrclib = true;
        if (strcmp(resp.providers[i].provider, "unison") == 0)        has_unison = true;
    }
    CHK(has_yt && has_lrclib && !has_unison);
    lrc_response_free(&resp);

    /* URL comparison test */
    const char *ids[2] = { "4NRXx6U8ABQ", "dQw4w9WgXcQ" };
    lrc_url_comparison cmp;
    CHK(lrc_compare_youtube_music_urls(&ctx, ids, 2, NULL, NULL, NULL, &cmp) == FW_OK);
    CHK(cmp.candidate_count == 2 && cmp.pairwise_count == 1);
    CHK(fabs(cmp.pairwise[0].sequence_similarity - 100.0) < 1e-9);
    lrc_url_comparison_free(&cmp);

    lrc_query_free(&q);
    fw_http_destroy(ctx.client);
    fw_http_destroy(ctx.fast);

    printf("test_lrc_pipeline: ALL PASSED\n");
    return 0;
}
