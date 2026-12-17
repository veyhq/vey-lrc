#include "lrc_core.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHK(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #cond); \
        return 1; \
    } \
} while (0)

static char *read_file(const char *path, size_t *out_len) {
    FILE *f = fopen(path, "rb");
    if (!f) return NULL;
    fseek(f, 0, SEEK_END);
    long sz = ftell(f);
    fseek(f, 0, SEEK_SET);
    char *buf = (char *)malloc((size_t)sz + 1);
    size_t n = fread(buf, 1, (size_t)sz, f);
    buf[n] = '\0';
    fclose(f);
    if (out_len) *out_len = n;
    return buf;
}

int main(void) {
    /* 1. ISRC, URL, normalize, identity_title */
    CHK(lrc_valid_isrc("USUG11904206"));
    CHK(!lrc_valid_isrc("BAD"));

    char *svc = NULL, *id = NULL;
    CHK(lrc_parse_track_url("https://music.youtube.com/watch?v=4NRXx6U8ABQ&si=abc", &svc, &id));
    CHK(strcmp(svc, "youtube") == 0 && strcmp(id, "4NRXx6U8ABQ") == 0);
    free(svc); free(id);

    CHK(lrc_parse_track_url("https://open.spotify.com/track/0VjIjW4GlUZAMYd2vXMi3b", &svc, &id));
    CHK(strcmp(svc, "spotify") == 0 && strcmp(id, "0VjIjW4GlUZAMYd2vXMi3b") == 0);
    free(svc); free(id);

    CHK(lrc_parse_track_url("https://music.apple.com/us/album/x/1?i=1488408568", &svc, &id));
    CHK(strcmp(svc, "apple_music") == 0 && strcmp(id, "1488408568") == 0);
    free(svc); free(id);

    char *n1 = lrc_normalize("Blinding Lights (Remastered 2020) feat. Guest");
    CHK(strcmp(n1, "blindinglights") == 0);
    free(n1);

    char *id1 = lrc_identity_title("Song (Remastered 2011) (Live)");
    CHK(strcmp(id1, "Song  (Live)") == 0);
    free(id1);

    /* 2. Compare Kugou lrc_one() output against Rust oracle golden kugou_one.json */
    char path[512];
    snprintf(path, sizeof(path), "%s/kugou_decrypted.krc", LRC_GOLDEN_DIR);
    size_t klen = 0;
    char *krc = read_file(path, &klen);
    CHK(krc != NULL);

    lrc_alt_list list = {0};
    CHK(lrc_one("kugou", krc, "Blinding Lights", "The Weeknd", "After Hours", &list));
    CHK(list.count == 1);
    free(krc);

    snprintf(path, sizeof(path), "%s/kugou_one.json", LRC_GOLDEN_DIR);
    yyjson_doc *gdoc = yyjson_read_file(path, 0, NULL, NULL);
    CHK(gdoc != NULL);
    yyjson_val *g0 = yyjson_arr_get_first(yyjson_doc_get_root(gdoc));
    CHK(g0 != NULL);
    CHK(strcmp(list.items[0].sync_type, fw_json_str(g0, "sync_type")) == 0);
    uint64_t gpri = 0;
    CHK(fw_json_u64(g0, "priority", &gpri));
    CHK(list.items[0].priority == (uint32_t)gpri);
    CHK(strcmp(list.items[0].ttml, fw_json_str(g0, "ttml")) == 0);
    yyjson_doc_free(gdoc);

    /* 3. Deduplication & validation */
    lrc_alt_list dup_test = {0};
    lrc_one("lrclib", "hello world\nsecond line", "T", "A", NULL, &dup_test);
    lrc_one("lrclib", "[00:01.00]hello world\n[00:02.00]second line", "T", "A", NULL, &dup_test);
    lrc_deduplicate(&dup_test, true);
    CHK(dup_test.count == 1);
    CHK(strcmp(dup_test.items[0].sync_type, "synced") == 0);

    lrc_query q = {0};
    q.title = fw_strdup("T"); q.artist = fw_strdup("A");
    lrc_track_meta m = {0};
    lrc_apply_candidate_validation(&dup_test, &q, &m);
    CHK(dup_test.count == 1);

    lrc_response resp;
    lrc_finalize_response(&q, &m, &dup_test, NULL, 0, &resp);
    CHK(resp.provider_count == 1 && resp.priority_count == 1);
    char *rjson = lrc_response_to_json(&resp, false);
    CHK(rjson != NULL && strstr(rjson, "\"lrclib\"") != NULL);
    free(rjson);

    lrc_response_free(&resp);
    lrc_query_free(&q);
    lrc_alt_list_free(&list);

    printf("test_lrc_core: ALL PASSED\n");
    return 0;
}
