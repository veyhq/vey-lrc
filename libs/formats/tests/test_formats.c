#include "lrc_formats.h"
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
    while (n > 0 && (buf[n - 1] == '\n' || buf[n - 1] == '\r' || buf[n - 1] == ' ')) buf[--n] = '\0';
    if (out_len) *out_len = n;
    return buf;
}

int main(void) {
    printf("1: lrc\n"); fflush(stdout);
    /* 1. Multi-timestamp LRC + ELRC */
    const char *lrc = "[ti:Song]\n[ar:Artist]\n[offset:500]\n[00:01.20][00:10.00]Hello <00:10.50>world\n";
    lrc_parse_result res;
    CHK(lrc_parse_any(lrc, strlen(lrc), &res) == FW_OK);
    CHK(strcmp(res.format, "elrc") == 0);
    CHK(strcmp(res.sync_type, "wordsync") == 0);
    CHK(res.ttml_info.parsed.line_count == 2);
    CHK(res.ttml_info.parsed.lines[0].start_ms == 1200);
    CHK(res.ttml_info.parsed.lines[1].start_ms == 10000);
    CHK(strcmp(res.ttml_info.parsed.lines[0].text, "Hello world") == 0);
    CHK(res.ttml_info.parsed.lines[0].word_count == 1);
    CHK(res.ttml_info.parsed.lines[0].words[0].start_ms == 10500);
    lrc_parse_result_free(&res);

    printf("2: yaml\n"); fflush(stdout);
    /* 2. Lyricsfile YAML */
    const char *yaml =
        "version: 1\nmetadata:\n  language: en\nlines:\n"
        "  - text: Hello world\n    start_ms: 1000\n    end_ms: 3000\n    speaker: v1\n"
        "    words:\n      - text: Hello\n        start_ms: 1000\n        end_ms: 1500\n"
        "      - text: world\n        start_ms: 1600\n        end_ms: 2500\n";
    CHK(lrc_parse_any(yaml, strlen(yaml), &res) == FW_OK);
    CHK(strcmp(res.format, "lyricsfile") == 0);
    CHK(strcmp(res.sync_type, "richsync") == 0);
    CHK(res.yaml_lang && strcmp(res.yaml_lang, "en") == 0);
    CHK(res.ttml_info.parsed.line_count == 1);
    CHK(res.ttml_info.parsed.lines[0].word_count == 2);
    lrc_parse_result_free(&res);

    printf("3: plain\n"); fflush(stdout);
    /* 3. Plain text */
    const char *plain = "Line one\n\nLine two\n";
    CHK(lrc_parse_any(plain, strlen(plain), &res) == FW_OK);
    CHK(strcmp(res.format, "plain") == 0 && strcmp(res.sync_type, "plain") == 0);
    CHK(res.ttml_info.parsed.line_count == 2);
    lrc_parse_result_free(&res);

    printf("4: kugou\n"); fflush(stdout);
    /* 4. Real KuGou KRC fixture */
    char krc_path[512];
    snprintf(krc_path, sizeof(krc_path), "%s/kugou_blinding_lights_krc_b64.txt", LRC_FIXTURE_DIR);
    size_t klen = 0;
    char *k_b64 = read_file(krc_path, &klen);
    CHK(k_b64 != NULL);
    fw_buf kraw; fw_buf_init(&kraw);
    CHK(fw_base64_decode(&kraw, k_b64, klen));
    free(k_b64);
    char *ktxt = NULL; size_t ktxt_len = 0;
    CHK(lrc_kugou_decrypt_krc((const uint8_t *)kraw.data, kraw.len, &ktxt, &ktxt_len) == FW_OK);
    fw_buf_free(&kraw);
    CHK(lrc_parse_any(ktxt, ktxt_len, &res) == FW_OK);
    CHK(strcmp(res.format, "krc") == 0 && strcmp(res.sync_type, "richsync") == 0);
    CHK(res.ttml_info.parsed.line_count > 10);
    CHK(strcmp(res.ttml_info.parsed.lines[0].text, "Blinding Lights - The Weeknd") == 0);
    free(ktxt);
    lrc_parse_result_free(&res);

    printf("5: qq\n"); fflush(stdout);
    /* 5. Real QQ QRC hex fixture */
    char qrc_path[512];
    snprintf(qrc_path, sizeof(qrc_path), "%s/qq_blinding_lights_qrc_hex.txt", LRC_FIXTURE_DIR);
    size_t qlen = 0;
    char *q_hex = read_file(qrc_path, &qlen);
    CHK(q_hex != NULL);
    char *qxml = NULL; size_t qxml_len = 0;
    CHK(lrc_qq_decrypt_qrc_hex(q_hex, qlen, &qxml, &qxml_len) == FW_OK);
    free(q_hex);
    char *qrc_body = NULL; size_t qrc_len = 0;
    CHK(lrc_qq_process_lyric_content(qxml, qxml_len, &qrc_body, &qrc_len) == FW_OK);
    free(qxml);
    CHK(lrc_parse_any(qrc_body, qrc_len, &res) == FW_OK);
    CHK(strcmp(res.format, "qrc") == 0 && strcmp(res.sync_type, "richsync") == 0);
    CHK(strcmp(res.ttml_info.parsed.lines[0].text, "Blinding Lights - The Weeknd") == 0);
    free(qrc_body);
    lrc_parse_result_free(&res);

    printf("test_lrc_formats: ALL PASSED\n");
    return 0;
}
