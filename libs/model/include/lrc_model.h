#ifndef LRC_MODEL_H
#define LRC_MODEL_H

#include "vey_fw.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef struct lrc_word {
    uint64_t start_ms;
    bool     has_end_ms;
    uint64_t end_ms;
    bool     start_time_explicit;
    bool     is_background;
    bool     is_explicit;
    char    *speaker; /* optional */
    char    *text;
} lrc_word;

typedef struct lrc_translation {
    char *lang;
    char *text;
} lrc_translation;

typedef struct lrc_line {
    bool      has_start_ms;
    uint64_t  start_ms;
    bool      has_end_ms;
    uint64_t  end_ms;
    bool      is_background;
    char     *speaker;
    char     *key;
    char     *text;
    char     *translation;
    char     *romanization;
    lrc_word *words;
    size_t    word_count;
    lrc_translation *translations;
    size_t    translation_count;
    lrc_word *timed_roman;
    size_t    timed_roman_count;
} lrc_line;

typedef struct lrc_parsed {
    char      *title;
    char      *artist;
    char      *album;
    char      *language;
    char     **songwriters;
    size_t     songwriter_count;
    lrc_line  *lines;
    size_t     line_count;
} lrc_parsed;

void lrc_parsed_init(lrc_parsed *p);
void lrc_parsed_free(lrc_parsed *p);
void lrc_line_free(lrc_line *l);
bool lrc_parsed_clone(const lrc_parsed *src, lrc_parsed *dst);

/* Build plain text joining line.text with '\n' */
char *lrc_parsed_plain_text(const lrc_parsed *p);

#ifdef __cplusplus
}
#endif

#endif /* LRC_MODEL_H */
