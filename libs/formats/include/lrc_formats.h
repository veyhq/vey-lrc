#ifndef LRC_FORMATS_H
#define LRC_FORMATS_H

#include "lrc_ttml.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef struct lrc_parse_result {
    lrc_ttml_doc_info ttml_info; /* parsed lyrics + any TTML meta */
    char             *format;    /* "ttml", "lrc", "elrc", "qrc", "krc", "lyricsfile", "plain" */
    char             *sync_type; /* "richsync", "wordsync", "synced", "plain" */
    char             *yaml_lang; /* if lyricsfile metadata.language present */
} lrc_parse_result;

void lrc_parse_result_free(lrc_parse_result *r);

/* Parse any supported lyric format (auto-detects Lyricsfile YAML, KRC, QRC, TTML, LRC/ELRC, plain). */
fw_status lrc_parse_any(const char *raw, size_t len, lrc_parse_result *out);

/* Parse `[mm:ss.xxx]` / `<mm:ss,xx>` timestamp -> milliseconds. */
uint64_t lrc_parse_lrc_time(const char *tag, size_t len);

/* Format-specific helpers exposed for providers (KuGou KRC / QQ QRC / AZLyrics HTML) */
fw_status lrc_kugou_decrypt_krc(const uint8_t *bytes, size_t len, char **out_text, size_t *out_len);
fw_status lrc_qq_decrypt_qrc_hex(const char *hex, size_t len, char **out_xml, size_t *out_len);
fw_status lrc_qq_process_lyric_content(const char *xml, size_t len, char **out_qrc, size_t *out_len);

#ifdef __cplusplus
}
#endif

#endif /* LRC_FORMATS_H */
