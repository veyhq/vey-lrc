#include "lrc_model.h"
#include <stdlib.h>
#include <string.h>

void lrc_parsed_init(lrc_parsed *p) {
    if (!p) return;
    memset(p, 0, sizeof(*p));
}

static void free_word(lrc_word *w) {
    if (!w) return;
    free(w->speaker);
    free(w->text);
    memset(w, 0, sizeof(*w));
}

void lrc_line_free(lrc_line *l) {
    if (!l) return;
    free(l->speaker);
    free(l->key);
    free(l->text);
    free(l->translation);
    free(l->romanization);
    for (size_t i = 0; i < l->word_count; i++) free_word(&l->words[i]);
    free(l->words);
    for (size_t i = 0; i < l->translation_count; i++) {
        free(l->translations[i].lang);
        free(l->translations[i].text);
    }
    free(l->translations);
    for (size_t i = 0; i < l->timed_roman_count; i++) free_word(&l->timed_roman[i]);
    free(l->timed_roman);
    memset(l, 0, sizeof(*l));
}

void lrc_parsed_free(lrc_parsed *p) {
    if (!p) return;
    free(p->title);
    free(p->artist);
    free(p->album);
    free(p->language);
    for (size_t i = 0; i < p->songwriter_count; i++) free(p->songwriters[i]);
    free(p->songwriters);
    for (size_t i = 0; i < p->line_count; i++) lrc_line_free(&p->lines[i]);
    free(p->lines);
    memset(p, 0, sizeof(*p));
}

static bool clone_word(const lrc_word *src, lrc_word *dst) {
    memset(dst, 0, sizeof(*dst));
    dst->start_ms = src->start_ms;
    dst->has_end_ms = src->has_end_ms;
    dst->end_ms = src->end_ms;
    dst->start_time_explicit = src->start_time_explicit;
    dst->is_background = src->is_background;
    dst->is_explicit = src->is_explicit;
    if (src->speaker) { dst->speaker = fw_strdup(src->speaker); if (!dst->speaker) return false; }
    if (src->text)    { dst->text = fw_strdup(src->text);       if (!dst->text) { free(dst->speaker); return false; } }
    return true;
}

bool lrc_parsed_clone(const lrc_parsed *src, lrc_parsed *dst) {
    if (!src || !dst) return false;
    lrc_parsed_init(dst);
    if (src->title)    { dst->title    = fw_strdup(src->title);    if (!dst->title) goto fail; }
    if (src->artist)   { dst->artist   = fw_strdup(src->artist);   if (!dst->artist) goto fail; }
    if (src->album)    { dst->album    = fw_strdup(src->album);    if (!dst->album) goto fail; }
    if (src->language) { dst->language = fw_strdup(src->language); if (!dst->language) goto fail; }
    if (src->songwriter_count > 0) {
        dst->songwriters = (char **)calloc(src->songwriter_count, sizeof(char *));
        if (!dst->songwriters) goto fail;
        for (size_t i = 0; i < src->songwriter_count; i++) {
            dst->songwriters[i] = fw_strdup(src->songwriters[i] ? src->songwriters[i] : "");
            if (!dst->songwriters[i]) goto fail;
            dst->songwriter_count++;
        }
    }
    if (src->line_count > 0) {
        dst->lines = (lrc_line *)calloc(src->line_count, sizeof(lrc_line));
        if (!dst->lines) goto fail;
        for (size_t i = 0; i < src->line_count; i++) {
            const lrc_line *sl = &src->lines[i];
            lrc_line *dl = &dst->lines[i];
            dl->has_start_ms = sl->has_start_ms;
            dl->start_ms = sl->start_ms;
            dl->has_end_ms = sl->has_end_ms;
            dl->end_ms = sl->end_ms;
            dl->is_background = sl->is_background;
            if (sl->speaker)      { dl->speaker = fw_strdup(sl->speaker);           if (!dl->speaker) goto fail_line; }
            if (sl->key)          { dl->key = fw_strdup(sl->key);                   if (!dl->key) goto fail_line; }
            if (sl->text)         { dl->text = fw_strdup(sl->text);                 if (!dl->text) goto fail_line; }
            if (sl->translation)  { dl->translation = fw_strdup(sl->translation);   if (!dl->translation) goto fail_line; }
            if (sl->romanization) { dl->romanization = fw_strdup(sl->romanization); if (!dl->romanization) goto fail_line; }
            if (sl->word_count > 0) {
                dl->words = (lrc_word *)calloc(sl->word_count, sizeof(lrc_word));
                if (!dl->words) goto fail_line;
                for (size_t j = 0; j < sl->word_count; j++) {
                    if (!clone_word(&sl->words[j], &dl->words[j])) goto fail_line;
                    dl->word_count++;
                }
            }
            if (sl->translation_count > 0) {
                dl->translations = (lrc_translation *)calloc(sl->translation_count, sizeof(lrc_translation));
                if (!dl->translations) goto fail_line;
                for (size_t j = 0; j < sl->translation_count; j++) {
                    dl->translations[j].lang = fw_strdup(sl->translations[j].lang ? sl->translations[j].lang : "");
                    dl->translations[j].text = fw_strdup(sl->translations[j].text ? sl->translations[j].text : "");
                    if (!dl->translations[j].lang || !dl->translations[j].text) goto fail_line;
                    dl->translation_count++;
                }
            }
            if (sl->timed_roman_count > 0) {
                dl->timed_roman = (lrc_word *)calloc(sl->timed_roman_count, sizeof(lrc_word));
                if (!dl->timed_roman) goto fail_line;
                for (size_t j = 0; j < sl->timed_roman_count; j++) {
                    if (!clone_word(&sl->timed_roman[j], &dl->timed_roman[j])) goto fail_line;
                    dl->timed_roman_count++;
                }
            }
            dst->line_count++;
            continue;
        fail_line:
            dst->line_count++;
            goto fail;
        }
    }
    return true;
fail:
    lrc_parsed_free(dst);
    return false;
}

char *lrc_parsed_plain_text(const lrc_parsed *p) {
    fw_buf b;
    fw_buf_init(&b);
    if (!p) return fw_buf_take(&b, NULL);
    for (size_t i = 0; i < p->line_count; i++) {
        if (i > 0) fw_buf_putc(&b, '\n');
        if (p->lines[i].text) fw_buf_puts(&b, p->lines[i].text);
    }
    return fw_buf_take(&b, NULL);
}
