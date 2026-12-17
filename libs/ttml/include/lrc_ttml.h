#ifndef LRC_TTML_H
#define LRC_TTML_H

#include "lrc_model.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef struct lrc_ttml_meta_kv {
    char *key;
    char *value;
} lrc_ttml_meta_kv;

typedef struct lrc_ttml_doc_info {
    lrc_parsed        parsed;
    char             *sync_type; /* "richsync", "wordsync", "synced", "plain" */
    lrc_ttml_meta_kv *meta_kvs;
    size_t            meta_kv_count;
    char            **titles;
    size_t            title_count;
    char            **names;
    size_t            name_count;
    char            **writers;
    size_t            writer_count;
} lrc_ttml_doc_info;

void lrc_ttml_doc_info_free(lrc_ttml_doc_info *info);

/* Parse TTML clock ("01:02.345", "61s", "500ms", "1.5h") -> milliseconds. */
bool lrc_ttml_parse_clock(const char *s, size_t len, uint64_t *out_ms);

/* Format milliseconds as vey-lrc canonical TTML clock ("1:02.003" or "4.500s"). */
void lrc_ttml_format_clock(uint64_t ms, char *buf, size_t cap);

/* Parse TTML XML into lrc_parsed + metadata; returns FW_OK or FW_ERR_PARSE. */
fw_status lrc_ttml_parse(const char *xml, size_t len, lrc_ttml_doc_info *out);

/* Serialize lrc_parsed into canonical TTML XML (caller free()s *out_xml).
   source_format may be "qrc", "krc", "lrc", "elrc", etc. (qrc/krc adjust relative word times). */
fw_status lrc_ttml_to_xml(const lrc_parsed *lyrics, const char *sync_type, const char *source_format, char **out_xml, size_t *out_len);

#ifdef __cplusplus
}
#endif

#endif /* LRC_TTML_H */
