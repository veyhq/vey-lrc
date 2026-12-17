#include "lrc_providers.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHK(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #cond); \
        return 1; \
    } \
} while (0)

static fw_status mock_provider_transport(void *user, const fw_http_request *req, fw_http_response *resp,
                                         fw_http_chunk_fn stream_cb, void *stream_user) {
    (void)user; (void)stream_cb; (void)stream_user;
    resp->http_code = 200;
    resp->status = FW_OK;
    if (strstr(req->url, "api.lyrics.ovh")) {
        fw_buf_puts(&resp->body, "{\"lyrics\":\"Hello world\\nSecond line\"}");
    } else if (strstr(req->url, "lrclib.net/api/get")) {
        fw_buf_puts(&resp->body,
            "{\"id\":42,\"trackName\":\"Test Song\",\"artistName\":\"Test Artist\","
            "\"syncedLyrics\":\"[00:01.00]Hello world\\n[00:02.00]Second line\"}");
    } else if (strstr(req->url, "lrclib.net/api/search")) {
        fw_buf_puts(&resp->body, "[]");
    } else if (strstr(req->url, "music.youtube.com/youtubei/v1/next")) {
        fw_buf_puts(&resp->body,
            "{\"contents\":{\"singleColumnMusicWatchNextResultsRenderer\":{\"tabbedRenderer\":"
            "{\"watchNextTabbedResultsRenderer\":{\"tabs\":[{\"tabRenderer\":{\"title\":\"Lyrics\","
            "\"endpoint\":{\"browseEndpoint\":{\"browseId\":\"MPLYt_test123\"}}}}]}}}}}");
    } else if (strstr(req->url, "music.youtube.com/youtubei/v1/browse")) {
        fw_buf_puts(&resp->body,
            "{\"contents\":{\"sectionListRenderer\":{\"contents\":[{\"musicDescriptionShelfRenderer\":"
            "{\"description\":{\"runs\":[{\"text\":\"Hello world\\nSecond line\"}]}}}]}}}");
    } else {
        resp->http_code = 404;
    }
    return FW_OK;
}

int main(void) {
    fw_http_config cfg = { 4000, 2000, 2*1024*1024, NULL, mock_provider_transport, NULL };
    lrc_http_ctx ctx;
    ctx.client = fw_http_create(&cfg);
    ctx.fast   = fw_http_create(&cfg);
    ctx.cancel_flag = NULL;

    lrc_query q = {0};
    q.title = fw_strdup("Test Song");
    q.artist = fw_strdup("Test Artist");
    q.video_id = fw_strdup("4NRXx6U8ABQ");
    q.full = true;

    lrc_alt_list out = {0};
    char err[256] = {0};
    CHK(lrc_fetch_lyricsovh(&ctx, &q, &out, err, sizeof(err)) == FW_OK);
    CHK(out.count == 1 && strcmp(out.items[0].provider, "lyrics.ovh") == 0);

    CHK(lrc_fetch_lrclib(&ctx, &q, &out, err, sizeof(err)) == FW_OK);
    CHK(out.count == 2 && strcmp(out.items[1].sync_type, "synced") == 0);

    CHK(lrc_fetch_youtube_music(&ctx, &q, &out, err, sizeof(err)) == FW_OK);
    CHK(out.count == 3 && strcmp(out.items[2].provider, "youtube music") == 0);

    char *cleaned = lrc_clean_yt_oembed_title("The Weeknd - Blinding Lights (Official Video) [4K Remaster]", "The Weeknd");
    CHK(strcmp(cleaned, "Blinding Lights") == 0);
    free(cleaned);

    lrc_alt_list_free(&out);
    lrc_query_free(&q);
    fw_http_destroy(ctx.client);
    fw_http_destroy(ctx.fast);

    printf("test_lrc_providers: ALL PASSED\n");
    return 0;
}
