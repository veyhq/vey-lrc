#include "lrc_formats.h"
#include <ctype.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

void lrc_parse_result_free(lrc_parse_result *r) {
    if (!r) return;
    lrc_ttml_doc_info_free(&r->ttml_info);
    free(r->format);
    free(r->sync_type);
    free(r->yaml_lang);
    memset(r, 0, sizeof(*r));
}

/* --------------------------------------------------------------- LRC timestamp */
uint64_t lrc_parse_lrc_time(const char *tag, size_t len) {
    if (!tag || len == 0) return 0;
    while (len > 0 && (*tag == '[' || *tag == '<' || isspace((unsigned char)*tag))) { tag++; len--; }
    while (len > 0 && (tag[len - 1] == ']' || tag[len - 1] == '>' || isspace((unsigned char)tag[len - 1]))) len--;

    char buf[64];
    if (len >= sizeof(buf)) len = sizeof(buf) - 1;
    for (size_t i = 0; i < len; i++) buf[i] = (tag[i] == ',') ? '.' : tag[i];
    buf[len] = '\0';

    char *c1 = strchr(buf, ':');
    uint64_t minutes = 0;
    const char *sec_str = "0";
    const char *frac_str = NULL;
    if (c1) {
        *c1 = '\0';
        minutes = strtoull(buf, NULL, 10);
        sec_str = c1 + 1;
        char *c2 = strchr((char *)sec_str, ':');
        if (c2) {
            *c2 = '\0';
            frac_str = c2 + 1;
        }
    } else {
        minutes = strtoull(buf, NULL, 10);
    }

    uint64_t millis = 0;
    if (frac_str) {
        uint64_t secs = strtoull(sec_str, NULL, 10);
        char fbuf[64];
        snprintf(fbuf, sizeof(fbuf), "0.%s", frac_str);
        double frac = strtod(fbuf, NULL);
        millis = secs * 1000ULL + (uint64_t)llround(frac * 1000.0);
    } else {
        double secs = strtod(sec_str, NULL);
        millis = (uint64_t)llround(secs * 1000.0);
    }
    return minutes * 60000ULL + millis;
}

/* --------------------------------------------------------------- Lyricsfile YAML */
static char *unquote_yaml_alloc(const char *raw, size_t len) {
    while (len > 0 && isspace((unsigned char)*raw)) { raw++; len--; }
    while (len > 0 && isspace((unsigned char)raw[len - 1])) len--;

    fw_buf b;
    fw_buf_init(&b);
    if (len >= 2 && raw[0] == '\'' && raw[len - 1] == '\'') {
        for (size_t i = 1; i + 1 < len; i++) {
            if (raw[i] == '\'' && i + 2 < len && raw[i + 1] == '\'') { fw_buf_putc(&b, '\''); i++; }
            else fw_buf_putc(&b, raw[i]);
        }
    } else if (len >= 2 && raw[0] == '"' && raw[len - 1] == '"') {
        for (size_t i = 1; i + 1 < len; i++) {
            if (raw[i] == '\\' && i + 2 < len) {
                char nx = raw[i + 1];
                if (nx == '"')      { fw_buf_putc(&b, '"'); i++; }
                else if (nx == '\\'){ fw_buf_putc(&b, '\\'); i++; }
                else if (nx == 'n') { fw_buf_putc(&b, '\n'); i++; }
                else if (nx == 't') { fw_buf_putc(&b, '\t'); i++; }
                else fw_buf_putc(&b, raw[i]);
            } else {
                fw_buf_putc(&b, raw[i]);
            }
        }
    } else {
        fw_buf_append(&b, raw, len);
    }
    return fw_buf_take(&b, NULL);
}

static bool starts_with_token(const char *s, size_t len, const char *prefix) {
    size_t pl = strlen(prefix);
    return len >= pl && memcmp(s, prefix, pl) == 0;
}

static char *extract_lyricsfile_language(const char *raw, size_t len) {
    bool in_meta = false;
    size_t i = 0;
    while (i < len) {
        size_t lstart = i;
        while (i < len && raw[i] != '\n' && raw[i] != '\r') i++;
        size_t lend = i;
        if (i < len && raw[i] == '\r') i++;
        if (i < len && raw[i] == '\n') i++;

        const char *line = raw + lstart;
        size_t llen = lend - lstart;
        const char *tr = line;
        size_t trlen = llen;
        while (trlen > 0 && isspace((unsigned char)*tr)) { tr++; trlen--; }
        while (trlen > 0 && isspace((unsigned char)tr[trlen - 1])) trlen--;

        if (trlen == 9 && memcmp(tr, "metadata:", 9) == 0) {
            in_meta = true;
            continue;
        }
        if (in_meta) {
            if (llen > 0 && line[0] != ' ' && line[0] != '\t' && trlen > 0) break;
            if (starts_with_token(tr, trlen, "language:")) {
                char *lang = unquote_yaml_alloc(tr + 9, trlen - 9);
                if (lang && lang[0] && strcmp(lang, "null") != 0) return lang;
                free(lang);
            }
        }
    }
    return NULL;
}

typedef struct yaml_word_tmp {
    char *text;
    bool has_start;
    uint64_t start_ms;
    bool has_end;
    uint64_t end_ms;
} yaml_word_tmp;

static void yaml_flush_word(yaml_word_tmp *w, lrc_line *cur_line, bool *has_word) {
    if (!*has_word || !cur_line) return;
    *has_word = false;
    if (w->has_start && w->text) {
        char *tr = fw_trim_inplace(w->text);
        if (tr[0]) {
            lrc_word *nw = (lrc_word *)realloc(cur_line->words, (cur_line->word_count + 1) * sizeof(lrc_word));
            if (nw) {
                cur_line->words = nw;
                lrc_word *dw = &nw[cur_line->word_count++];
                memset(dw, 0, sizeof(*dw));
                dw->start_ms = w->start_ms;
                dw->has_end_ms = w->has_end;
                dw->end_ms = w->end_ms;
                dw->speaker = cur_line->speaker ? fw_strdup(cur_line->speaker) : NULL;
                dw->is_background = cur_line->is_background;
                dw->text = fw_strdup(tr);
            }
        }
    }
    free(w->text);
    memset(w, 0, sizeof(*w));
}

static void yaml_flush_line(lrc_line *cur_line, bool *has_line, yaml_word_tmp *w, bool *has_word, lrc_parsed *out) {
    yaml_flush_word(w, cur_line, has_word);
    if (!*has_line) return;
    *has_line = false;
    bool non_empty_txt = cur_line->text && fw_trim_inplace(cur_line->text)[0] != '\0';
    if (non_empty_txt || cur_line->word_count > 0) {
        lrc_line *nl = (lrc_line *)realloc(out->lines, (out->line_count + 1) * sizeof(lrc_line));
        if (nl) {
            out->lines = nl;
            nl[out->line_count++] = *cur_line;
            memset(cur_line, 0, sizeof(*cur_line));
            return;
        }
    }
    lrc_line_free(cur_line);
}

static void apply_yaml_kv(const char *k, size_t kl, const char *v, size_t vl, bool in_word, yaml_word_tmp *cw, lrc_line *cl, bool *has_w_indent, size_t *w_indent, size_t indent) {
    while (kl > 0 && isspace((unsigned char)*k)) { k++; kl--; }
    while (kl > 0 && isspace((unsigned char)k[kl - 1])) kl--;
    while (vl > 0 && isspace((unsigned char)*v)) { v++; vl--; }
    while (vl > 0 && isspace((unsigned char)v[vl - 1])) vl--;

    if (in_word) {
        if (kl == 4 && memcmp(k, "text", 4) == 0) {
            free(cw->text);
            cw->text = unquote_yaml_alloc(v, vl);
        } else if (kl == 8 && memcmp(k, "start_ms", 8) == 0) {
            char buf[32];
            if (vl > 0 && vl < sizeof(buf)) { memcpy(buf, v, vl); buf[vl] = '\0'; cw->has_start = true; cw->start_ms = strtoull(buf, NULL, 10); }
        } else if (kl == 6 && memcmp(k, "end_ms", 6) == 0) {
            char buf[32];
            if (vl > 0 && vl < sizeof(buf)) { memcpy(buf, v, vl); buf[vl] = '\0'; cw->has_end = true; cw->end_ms = strtoull(buf, NULL, 10); }
        }
        return;
    }

    if (kl == 4 && memcmp(k, "text", 4) == 0) {
        free(cl->text);
        char *u = unquote_yaml_alloc(v, vl);
        cl->text = u ? fw_strdup(fw_trim_inplace(u)) : NULL;
        free(u);
    } else if (kl == 8 && memcmp(k, "start_ms", 8) == 0) {
        char buf[32];
        if (vl > 0 && vl < sizeof(buf)) { memcpy(buf, v, vl); buf[vl] = '\0'; cl->has_start_ms = true; cl->start_ms = strtoull(buf, NULL, 10); }
    } else if (kl == 6 && memcmp(k, "end_ms", 6) == 0) {
        char buf[32];
        if (vl > 0 && vl < sizeof(buf)) { memcpy(buf, v, vl); buf[vl] = '\0'; cl->has_end_ms = true; cl->end_ms = strtoull(buf, NULL, 10); }
    } else if ((kl == 7 && memcmp(k, "speaker", 7) == 0) ||
               (kl == 4 && memcmp(k, "part", 4) == 0) ||
               (kl == 5 && memcmp(k, "agent", 5) == 0)) {
        char *u = unquote_yaml_alloc(v, vl);
        if (u && u[0] && strcmp(u, "null") != 0) {
            free(cl->speaker);
            cl->speaker = u;
        } else {
            free(u);
        }
    } else if ((kl == 10 && memcmp(k, "background", 10) == 0) ||
               (kl == 13 && memcmp(k, "is_background", 13) == 0)) {
        cl->is_background = (vl == 4 && memcmp(v, "true", 4) == 0);
    } else if (kl == 5 && memcmp(k, "words", 5) == 0) {
        *has_w_indent = true;
        *w_indent = indent;
    }
}

static bool try_parse_lyricsfile_yaml(const char *raw, size_t len, lrc_parse_result *out) {
    const char *ws = raw;
    size_t rlen = len;
    while (rlen > 0 && isspace((unsigned char)*ws)) { ws++; rlen--; }
    if (!starts_with_token(ws, rlen, "version:") || !strstr(ws, "lines:")) return false;

    lrc_parsed_init(&out->ttml_info.parsed);
    lrc_line cur_line; memset(&cur_line, 0, sizeof(cur_line));
    yaml_word_tmp cur_word; memset(&cur_word, 0, sizeof(cur_word));
    bool has_line = false, has_word = false, in_lines = false, has_w_indent = false;
    size_t w_indent = 0;

    size_t i = 0;
    while (i < len) {
        size_t lstart = i;
        while (i < len && raw[i] != '\n' && raw[i] != '\r') i++;
        size_t lend = i;
        if (i < len && raw[i] == '\r') i++;
        if (i < len && raw[i] == '\n') i++;

        const char *line = raw + lstart;
        size_t llen = lend - lstart;
        size_t indent = 0;
        while (indent < llen && isspace((unsigned char)line[indent])) indent++;
        size_t trlen = llen - indent;
        const char *tr = line + indent;
        while (trlen > 0 && isspace((unsigned char)tr[trlen - 1])) trlen--;
        if (trlen == 0 || tr[0] == '#') continue;

        if (!in_lines) {
            if (trlen == 6 && memcmp(tr, "lines:", 6) == 0) in_lines = true;
            continue;
        }
        if (indent == 0 && tr[0] != '-') break;

        if (tr[0] == '-') {
            const char *item = tr + 1;
            size_t ilen = trlen - 1;
            while (ilen > 0 && isspace((unsigned char)*item)) { item++; ilen--; }

            if (has_w_indent && indent >= w_indent && has_line) {
                yaml_flush_word(&cur_word, &cur_line, &has_word);
                has_word = true;
                const char *col = memchr(item, ':', ilen);
                if (col) {
                    apply_yaml_kv(item, (size_t)(col - item), col + 1, ilen - (size_t)(col - item) - 1,
                                  true, &cur_word, &cur_line, &has_w_indent, &w_indent, indent);
                }
                continue;
            }
            yaml_flush_line(&cur_line, &has_line, &cur_word, &has_word, &out->ttml_info.parsed);
            has_w_indent = false;
            has_line = true;
            const char *col = memchr(item, ':', ilen);
            if (col) {
                apply_yaml_kv(item, (size_t)(col - item), col + 1, ilen - (size_t)(col - item) - 1,
                              false, &cur_word, &cur_line, &has_w_indent, &w_indent, indent);
            }
            continue;
        }

        if (trlen == 6 && memcmp(tr, "words:", 6) == 0) {
            has_w_indent = true;
            w_indent = indent;
            continue;
        }

        const char *col = memchr(tr, ':', trlen);
        if (col) {
            if (has_w_indent && indent > w_indent && has_word) {
                apply_yaml_kv(tr, (size_t)(col - tr), col + 1, trlen - (size_t)(col - tr) - 1,
                              true, &cur_word, &cur_line, &has_w_indent, &w_indent, indent);
            } else if (has_line) {
                has_w_indent = false;
                apply_yaml_kv(tr, (size_t)(col - tr), col + 1, trlen - (size_t)(col - tr) - 1,
                              false, &cur_word, &cur_line, &has_w_indent, &w_indent, indent);
            }
        }
    }
    yaml_flush_line(&cur_line, &has_line, &cur_word, &has_word, &out->ttml_info.parsed);
    if (out->ttml_info.parsed.line_count == 0) {
        lrc_parsed_free(&out->ttml_info.parsed);
        return false;
    }

    bool any_words = false, any_start = false;
    for (size_t k = 0; k < out->ttml_info.parsed.line_count; k++) {
        if (out->ttml_info.parsed.lines[k].word_count > 0) any_words = true;
        if (out->ttml_info.parsed.lines[k].has_start_ms) any_start = true;
    }
    out->format = fw_strdup("lyricsfile");
    out->sync_type = fw_strdup(any_words ? "richsync" : (any_start ? "synced" : "plain"));
    out->yaml_lang = extract_lyricsfile_language(raw, len);
    return true;
}

/* --------------------------------------------------------------- QRC / KRC scanners */
static bool parse_u64_digits(const char *s, size_t len, size_t *pos, uint64_t *out) {
    size_t p = *pos;
    if (p >= len || !isdigit((unsigned char)s[p])) return false;
    uint64_t v = 0;
    while (p < len && isdigit((unsigned char)s[p])) {
        v = v * 10ULL + (uint64_t)(s[p] - '0');
        p++;
    }
    *pos = p;
    *out = v;
    return true;
}

/* Match `(num,num)` or `(num,num,num)` at s[pos], or `<num,num>` / `<num,num,num>` */
static bool match_qk_word_tag(const char *s, size_t len, size_t pos, char open_ch, char close_ch,
                              size_t *end_pos, uint64_t *out_start, uint64_t *out_dur) {
    if (pos >= len || s[pos] != open_ch) return false;
    size_t p = pos + 1;
    uint64_t t0 = 0, dur = 0, extra = 0;
    if (!parse_u64_digits(s, len, &p, &t0)) return false;
    if (p >= len || s[p] != ',') return false;
    p++;
    if (!parse_u64_digits(s, len, &p, &dur)) return false;
    if (p < len && s[p] == ',') {
        p++;
        if (!parse_u64_digits(s, len, &p, &extra)) return false;
    }
    if (p >= len || s[p] != close_ch) return false;
    *end_pos = p + 1;
    *out_start = t0;
    *out_dur = dur;
    return true;
}

/* Match `[start,dur]` at beginning of a line */
static bool match_qk_line_hdr(const char *line, size_t len, uint64_t *out_start, uint64_t *out_dur, size_t *out_body_off) {
    if (len == 0 || line[0] != '[') return false;
    size_t p = 1;
    uint64_t st = 0, du = 0;
    if (!parse_u64_digits(line, len, &p, &st)) return false;
    if (p >= len || line[p] != ',') return false;
    p++;
    if (!parse_u64_digits(line, len, &p, &du)) return false;
    if (p >= len || line[p] != ']') return false;
    *out_start = st;
    *out_dur = du;
    *out_body_off = p + 1;
    return true;
}

static bool scan_qk_word_lines(const char *raw, size_t len, bool krc_mode, lrc_parse_result *out) {
    char open_ch = krc_mode ? '<' : '(';
    char close_ch = krc_mode ? '>' : ')';

    /* Quick pre-check matching Rust: any `[d,d]` line AND (for KRC, `<d,d>` without `(d,d)`) */
    bool has_line_hdr = false, has_krc = false, has_qrc = false;
    size_t i = 0;
    while (i < len) {
        size_t lstart = i;
        while (i < len && raw[i] != '\n' && raw[i] != '\r') i++;
        size_t lend = i;
        if (i < len && raw[i] == '\r') i++;
        if (i < len && raw[i] == '\n') i++;

        uint64_t st = 0, du = 0; size_t boff = 0;
        if (match_qk_line_hdr(raw + lstart, lend - lstart, &st, &du, &boff)) {
            has_line_hdr = true;
            const char *body = raw + lstart + boff;
            size_t blen = (lend - lstart) - boff;
            for (size_t k = 0; k < blen; k++) {
                size_t ep = 0; uint64_t ws = 0, wd = 0;
                if (body[k] == '<' && match_qk_word_tag(body, blen, k, '<', '>', &ep, &ws, &wd)) has_krc = true;
                if (body[k] == '(' && match_qk_word_tag(body, blen, k, '(', ')', &ep, &ws, &wd)) has_qrc = true;
            }
        }
    }
    if (!has_line_hdr) return false;
    if (krc_mode && (!has_krc || has_qrc)) return false;

    lrc_parsed_init(&out->ttml_info.parsed);
    i = 0;
    while (i < len) {
        size_t lstart = i;
        while (i < len && raw[i] != '\n' && raw[i] != '\r') i++;
        size_t lend = i;
        if (i < len && raw[i] == '\r') i++;
        if (i < len && raw[i] == '\n') i++;

        const char *line = raw + lstart;
        size_t llen = lend - lstart;
        uint64_t line_start = 0, line_dur = 0;
        size_t boff = 0;
        if (!match_qk_line_hdr(line, llen, &line_start, &line_dur, &boff)) continue;

        const char *content = line + boff;
        size_t clen = llen - boff;

        lrc_line l;
        memset(&l, 0, sizeof(l));
        l.has_start_ms = true;
        l.start_ms = line_start;
        l.has_end_ms = true;
        l.end_ms = line_start + line_dur;

        fw_buf plain_b;
        fw_buf_init(&plain_b);

        if (krc_mode) {
            /* KRC: `<rel,dur,0>word` — tag comes BEFORE word */
            size_t k = 0;
            while (k < clen) {
                size_t tag_end = 0; uint64_t ws = 0, wd = 0;
                if (content[k] == '<' && match_qk_word_tag(content, clen, k, '<', '>', &tag_end, &ws, &wd)) {
                    size_t n = tag_end;
                    while (n < clen) {
                        size_t nep = 0; uint64_t nws = 0, nwd = 0;
                        if (content[n] == '<' && match_qk_word_tag(content, clen, n, '<', '>', &nep, &nws, &nwd)) break;
                        n++;
                    }
                    char *wtxt = fw_strndup(content + tag_end, n - tag_end);
                    char *wtr = wtxt ? fw_trim_inplace(wtxt) : "";
                    if (wtr[0]) {
                        lrc_word *nw = (lrc_word *)realloc(l.words, (l.word_count + 1) * sizeof(lrc_word));
                        if (nw) {
                            l.words = nw;
                            lrc_word *w = &nw[l.word_count++];
                            memset(w, 0, sizeof(*w));
                            w->start_ms = ws;
                            w->has_end_ms = true;
                            w->end_ms = ws + wd;
                            w->text = fw_strdup(wtr);
                        }
                    }
                    free(wtxt);
                    k = tag_end;
                } else {
                    fw_buf_putc(&plain_b, content[k]);
                    k++;
                }
            }
        } else {
            /* QRC: `word(rel,dur)` — word comes BEFORE tag */
            size_t prev_end = 0;
            size_t k = 0;
            while (k < clen) {
                size_t tag_end = 0; uint64_t ws = 0, wd = 0;
                if (content[k] == '(' && match_qk_word_tag(content, clen, k, '(', ')', &tag_end, &ws, &wd)) {
                    char *wtxt = fw_strndup(content + prev_end, k - prev_end);
                    char *wtr = wtxt ? fw_trim_inplace(wtxt) : "";
                    if (wtr[0]) {
                        lrc_word *nw = (lrc_word *)realloc(l.words, (l.word_count + 1) * sizeof(lrc_word));
                        if (nw) {
                            l.words = nw;
                            lrc_word *w = &nw[l.word_count++];
                            memset(w, 0, sizeof(*w));
                            w->start_ms = ws;
                            w->has_end_ms = true;
                            w->end_ms = ws + wd;
                            w->text = fw_strdup(wtr);
                        }
                    }
                    free(wtxt);
                    k = tag_end;
                    prev_end = tag_end;
                } else {
                    fw_buf_putc(&plain_b, content[k]);
                    k++;
                }
            }
        }

        char *pt = plain_b.data ? fw_trim_inplace(plain_b.data) : "";
        if (pt[0]) {
            l.text = fw_strdup(pt);
            lrc_line *nl = (lrc_line *)realloc(out->ttml_info.parsed.lines, (out->ttml_info.parsed.line_count + 1) * sizeof(lrc_line));
            if (nl) {
                out->ttml_info.parsed.lines = nl;
                nl[out->ttml_info.parsed.line_count++] = l;
            } else {
                lrc_line_free(&l);
            }
        } else {
            lrc_line_free(&l);
        }
        fw_buf_free(&plain_b);
    }

    (void)open_ch; (void)close_ch;
    if (out->ttml_info.parsed.line_count == 0) {
        lrc_parsed_free(&out->ttml_info.parsed);
        return false;
    }
    out->format = fw_strdup(krc_mode ? "krc" : "qrc");
    out->sync_type = fw_strdup("richsync");
    return true;
}

/* --------------------------------------------------------------- LRC / ELRC scanner */
static bool match_lrc_bracket(const char *s, size_t len, size_t pos, char open_ch, char close_ch, size_t *end_pos) {
    if (pos >= len || s[pos] != open_ch) return false;
    size_t p = pos + 1;
    size_t min_digits = 0;
    while (p < len && isdigit((unsigned char)s[p]) && min_digits < 4) { p++; min_digits++; }
    if (min_digits == 0 || p >= len || s[p] != ':') return false;
    p++;
    if (p + 2 > len || !isdigit((unsigned char)s[p]) || !isdigit((unsigned char)s[p + 1])) return false;
    p += 2;
    if (p < len && (s[p] == '.' || s[p] == ',' || s[p] == ':')) {
        p++;
        size_t f = 0;
        while (p < len && isdigit((unsigned char)s[p]) && f < 3) { p++; f++; }
        if (f == 0) return false;
    }
    if (p >= len || s[p] != close_ch) return false;
    *end_pos = p + 1;
    return true;
}

static int cmp_line_start(const void *a, const void *b) {
    const lrc_line *la = (const lrc_line *)a;
    const lrc_line *lb = (const lrc_line *)b;
    if (la->has_start_ms != lb->has_start_ms) return la->has_start_ms ? 1 : -1;
    if (la->start_ms < lb->start_ms) return -1;
    if (la->start_ms > lb->start_ms) return 1;
    return 0;
}

static bool try_parse_lrc(const char *raw, size_t len, lrc_parse_result *out) {
    bool any_stamp = false;
    for (size_t k = 0; k < len; k++) {
        size_t ep = 0;
        if (raw[k] == '[' && match_lrc_bracket(raw, len, k, '[', ']', &ep)) { any_stamp = true; break; }
    }
    if (!any_stamp) return false;

    lrc_parsed_init(&out->ttml_info.parsed);
    bool any_words = false;
    size_t i = 0;
    while (i < len) {
        size_t lstart = i;
        while (i < len && raw[i] != '\n' && raw[i] != '\r') i++;
        size_t lend = i;
        if (i < len && raw[i] == '\r') i++;
        if (i < len && raw[i] == '\n') i++;

        const char *line = raw + lstart;
        size_t llen = lend - lstart;
        size_t off = 0;
        while (off < llen && isspace((unsigned char)line[off])) off++;
        size_t end = llen;
        while (end > off && isspace((unsigned char)line[end - 1])) end--;

        uint64_t stamps[16];
        size_t nstamps = 0;
        size_t ep = 0;
        while (off < end && match_lrc_bracket(line, end, off, '[', ']', &ep)) {
            if (nstamps < 16) stamps[nstamps++] = lrc_parse_lrc_time(line + off, ep - off);
            off = ep;
            while (off < end && isspace((unsigned char)line[off])) off++;
        }
        if (nstamps == 0 || off >= end) continue;

        const char *rest = line + off;
        size_t rlen = end - off;

        lrc_word *words = NULL;
        size_t nwords = 0;
        fw_buf plain_b;
        fw_buf_init(&plain_b);

        size_t k = 0;
        while (k < rlen) {
            size_t wep = 0;
            if (rest[k] == '<' && match_lrc_bracket(rest, rlen, k, '<', '>', &wep)) {
                uint64_t w_start = lrc_parse_lrc_time(rest + k, wep - k);
                size_t next_tag = wep;
                bool has_next = false;
                uint64_t next_start = 0;
                while (next_tag < rlen) {
                    size_t nep = 0;
                    if (rest[next_tag] == '<' && match_lrc_bracket(rest, rlen, next_tag, '<', '>', &nep)) {
                        has_next = true;
                        next_start = lrc_parse_lrc_time(rest + next_tag, nep - next_tag);
                        break;
                    }
                    next_tag++;
                }
                char *wtxt = fw_strndup(rest + wep, next_tag - wep);
                char *wtr = wtxt ? fw_trim_inplace(wtxt) : "";
                if (wtr[0]) {
                    lrc_word *nw = (lrc_word *)realloc(words, (nwords + 1) * sizeof(lrc_word));
                    if (nw) {
                        words = nw;
                        lrc_word *w = &nw[nwords++];
                        memset(w, 0, sizeof(*w));
                        w->start_ms = w_start;
                        w->has_end_ms = has_next;
                        w->end_ms = next_start;
                        w->text = fw_strdup(wtr);
                    }
                }
                free(wtxt);
                k = wep;
            } else {
                fw_buf_putc(&plain_b, rest[k]);
                k++;
            }
        }

        char *ltxt = fw_strdup(plain_b.data ? fw_trim_inplace(plain_b.data) : "");
        fw_buf_free(&plain_b);
        if (nwords > 0) any_words = true;

        for (size_t s = 0; s < nstamps; s++) {
            lrc_line l;
            memset(&l, 0, sizeof(l));
            l.has_start_ms = true;
            l.start_ms = stamps[s];
            l.text = fw_strdup(ltxt ? ltxt : "");
            if (nwords > 0) {
                l.words = (lrc_word *)calloc(nwords, sizeof(lrc_word));
                if (l.words) {
                    for (size_t wi = 0; wi < nwords; wi++) {
                        l.words[wi].start_ms = words[wi].start_ms;
                        l.words[wi].has_end_ms = words[wi].has_end_ms;
                        l.words[wi].end_ms = words[wi].end_ms;
                        l.words[wi].text = fw_strdup(words[wi].text);
                    }
                    l.word_count = nwords;
                }
            }
            lrc_line *nl = (lrc_line *)realloc(out->ttml_info.parsed.lines, (out->ttml_info.parsed.line_count + 1) * sizeof(lrc_line));
            if (nl) {
                out->ttml_info.parsed.lines = nl;
                nl[out->ttml_info.parsed.line_count++] = l;
            } else {
                lrc_line_free(&l);
            }
        }
        free(ltxt);
        for (size_t wi = 0; wi < nwords; wi++) free(words[wi].text);
        free(words);
    }

    if (out->ttml_info.parsed.line_count == 0) {
        lrc_parsed_free(&out->ttml_info.parsed);
        return false;
    }
    qsort(out->ttml_info.parsed.lines, out->ttml_info.parsed.line_count, sizeof(lrc_line), cmp_line_start);
    out->format = fw_strdup(any_words ? "elrc" : "lrc");
    out->sync_type = fw_strdup(any_words ? "wordsync" : "synced");
    return true;
}

/* --------------------------------------------------------------- auto-detect parse */
fw_status lrc_parse_any(const char *raw, size_t len, lrc_parse_result *out) {
    if (!raw || !out) return FW_ERR_INVALID;
    memset(out, 0, sizeof(*out));

    while (len > 0 && isspace((unsigned char)*raw)) { raw++; len--; }
    while (len > 0 && isspace((unsigned char)raw[len - 1])) len--;
    if (len == 0) return FW_ERR_NOT_FOUND;

    if (try_parse_lyricsfile_yaml(raw, len, out)) return FW_OK;
    if (scan_qk_word_lines(raw, len, true, out))  return FW_OK;
    if (scan_qk_word_lines(raw, len, false, out)) return FW_OK;

    if (raw[0] == '<') {
        fw_status st = lrc_ttml_parse(raw, len, &out->ttml_info);
        if (st == FW_OK) {
            out->format = fw_strdup("ttml");
            out->sync_type = fw_strdup(out->ttml_info.sync_type);
            return FW_OK;
        }
        return st == FW_ERR_NOT_FOUND ? FW_ERR_NOT_FOUND : FW_ERR_PARSE;
    }

    if (try_parse_lrc(raw, len, out)) return FW_OK;

    /* Plain lines */
    lrc_parsed_init(&out->ttml_info.parsed);
    size_t i = 0;
    while (i < len) {
        size_t lstart = i;
        while (i < len && raw[i] != '\n' && raw[i] != '\r') i++;
        size_t lend = i;
        if (i < len && raw[i] == '\r') i++;
        if (i < len && raw[i] == '\n') i++;

        const char *s = raw + lstart;
        size_t sl = lend - lstart;
        while (sl > 0 && isspace((unsigned char)*s)) { s++; sl--; }
        while (sl > 0 && isspace((unsigned char)s[sl - 1])) sl--;
        if (sl == 0) continue;

        lrc_line l;
        memset(&l, 0, sizeof(l));
        l.text = fw_strndup(s, sl);
        lrc_line *nl = (lrc_line *)realloc(out->ttml_info.parsed.lines, (out->ttml_info.parsed.line_count + 1) * sizeof(lrc_line));
        if (nl) {
            out->ttml_info.parsed.lines = nl;
            nl[out->ttml_info.parsed.line_count++] = l;
        } else {
            lrc_line_free(&l);
        }
    }
    if (out->ttml_info.parsed.line_count == 0) {
        lrc_parsed_free(&out->ttml_info.parsed);
        return FW_ERR_NOT_FOUND;
    }
    out->format = fw_strdup("plain");
    out->sync_type = fw_strdup("plain");
    return FW_OK;
}

/* --------------------------------------------------------------- KuGou KRC decrypt */
fw_status lrc_kugou_decrypt_krc(const uint8_t *bytes, size_t len, char **out_text, size_t *out_len) {
    static const uint8_t KRC_KEY[16] = {
        0x40, 0x47, 0x61, 0x77, 0x5E, 0x32, 0x74, 0x47,
        0x51, 0x36, 0x31, 0x2D, 0xCE, 0xD2, 0x6E, 0x69
    };
    if (!bytes || !out_text || len <= 4 || memcmp(bytes, "krc", 3) != 0) return FW_ERR_PARSE;
    size_t plen = len - 4;
    uint8_t *xored = (uint8_t *)malloc(plen);
    if (!xored) return FW_ERR_OOM;
    for (size_t i = 0; i < plen; i++) xored[i] = (uint8_t)(bytes[4 + i] ^ KRC_KEY[i & 15u]);

    fw_buf out;
    fw_buf_init(&out);
    fw_status st = fw_zlib_inflate(xored, plen, false, 4 * 1024 * 1024, &out);
    free(xored);
    if (st != FW_OK) {
        fw_buf_free(&out);
        return st;
    }
    /* Strip UTF-8 BOM if present */
    size_t start = (out.len >= 3 && (uint8_t)out.data[0] == 0xEF &&
                    (uint8_t)out.data[1] == 0xBB && (uint8_t)out.data[2] == 0xBF) ? 3 : 0;
    size_t flen = out.len - start;
    char *txt = fw_strndup(out.data ? out.data + start : "", flen);
    fw_buf_free(&out);
    if (!txt) return FW_ERR_OOM;
    *out_text = txt;
    if (out_len) *out_len = flen;
    return FW_OK;
}

/* --------------------------------------------------------------- QQ QRC TripleDES + zlib decrypt */
/* Exact bit-compatible port of vey-lrc / LyricsPlus qqmusic_crypto.go */
static const uint8_t QQ_QRC_KEY[24] = {
    '!','@','#',')','(','*','$','%','1','2','3','Z','X','C','!','@','!','@','#',')','(','N','H','L'
};

static const uint32_t QQ_DES_SBOX[8][64] = {
    {14,4,13,1,2,15,11,8,3,10,6,12,5,9,0,7,0,15,7,4,14,2,13,1,10,6,12,11,9,5,3,8,4,1,14,8,13,6,2,11,15,12,9,7,3,10,5,0,15,12,8,2,4,9,1,7,5,11,3,14,10,0,6,13},
    {15,1,8,14,6,11,3,4,9,7,2,13,12,0,5,10,3,13,4,7,15,2,8,15,12,0,1,10,6,9,11,5,0,14,7,11,10,4,13,1,5,8,12,6,9,3,2,15,13,8,10,1,3,15,4,2,11,6,7,12,0,5,14,9},
    {10,0,9,14,6,3,15,5,1,13,12,7,11,4,2,8,13,7,0,9,3,4,6,10,2,8,5,14,12,11,15,1,13,6,4,9,8,15,3,0,11,1,2,12,5,10,14,7,1,10,13,0,6,9,8,7,4,15,14,3,11,5,2,12},
    {7,13,14,3,0,6,9,10,1,2,8,5,11,12,4,15,13,8,11,5,6,15,0,3,4,7,2,12,1,10,14,9,10,6,9,0,12,11,7,13,15,1,3,14,5,2,8,4,3,15,0,6,10,10,13,8,9,4,5,11,12,7,2,14},
    {2,12,4,1,7,10,11,6,8,5,3,15,13,0,14,9,14,11,2,12,4,7,13,1,5,0,15,10,3,9,8,6,4,2,1,11,10,13,7,8,15,9,12,5,6,3,0,14,11,8,12,7,1,14,2,13,6,15,0,9,10,4,5,3},
    {12,1,10,15,9,2,6,8,0,13,3,4,14,7,5,11,10,15,4,2,7,12,9,5,6,1,13,14,0,11,3,8,9,14,15,5,2,8,12,3,7,0,4,10,1,13,11,6,4,3,2,12,9,5,15,10,11,14,1,7,6,0,8,13},
    {4,11,2,14,15,0,8,13,3,12,9,7,5,10,6,1,13,0,11,7,4,9,1,10,14,3,5,12,2,15,8,6,1,4,11,13,12,3,7,14,10,15,6,8,0,5,9,2,6,11,13,8,1,4,10,7,9,5,0,15,14,2,3,12},
    {13,2,8,4,6,15,11,1,10,9,3,14,5,0,12,7,1,15,13,8,10,3,7,4,12,5,6,11,0,14,9,2,7,11,4,1,9,12,14,2,0,6,10,13,15,3,5,8,2,1,14,7,4,10,8,13,15,12,9,0,3,5,6,11}
};
static const size_t QQ_KEY_PERM_C[28] = {56,48,40,32,24,16,8,0,57,49,41,33,25,17,9,1,58,50,42,34,26,18,10,2,59,51,43,35};
static const size_t QQ_KEY_PERM_D[28] = {62,54,46,38,30,22,14,6,61,53,45,37,29,21,13,5,60,52,44,36,28,20,12,4,27,19,11,3};
static const size_t QQ_KEY_COMPRESSION[48] = {13,16,10,23,0,4,2,27,14,5,20,9,22,18,11,3,25,7,15,6,26,19,12,1,40,51,30,36,46,54,29,39,50,44,32,47,43,48,38,55,33,52,45,41,49,35,28,31};
static const uint32_t QQ_KEY_RND_SHIFT[16] = {1,1,2,2,2,2,2,2,1,2,2,2,2,2,2,1};

static uint32_t qq_bitnum(const uint8_t *a, size_t b, uint32_t c) {
    size_t byte_idx = (b / 32u) * 4u + 3u - ((b % 32u) / 8u);
    return (uint32_t)((a[byte_idx] >> (7u - (b % 8u))) & 1u) << c;
}
static uint32_t qq_bitnum_intr(uint32_t a, uint32_t b, uint32_t c) {
    return ((a >> (31u - b)) & 1u) << c;
}
static uint32_t qq_bitnum_intl(uint32_t a, uint32_t b, uint32_t c) {
    return ((a << b) & 0x80000000u) >> c;
}
static size_t qq_sbox_bit(uint8_t a) {
    return (size_t)((a & 32u) | ((a & 31u) >> 1u) | ((a & 1u) << 4u));
}

static void qq_initial_perm(const uint8_t *in, uint32_t *s0, uint32_t *s1) {
    *s0 = qq_bitnum(in,57,31)|qq_bitnum(in,49,30)|qq_bitnum(in,41,29)|qq_bitnum(in,33,28)|
          qq_bitnum(in,25,27)|qq_bitnum(in,17,26)|qq_bitnum(in, 9,25)|qq_bitnum(in, 1,24)|
          qq_bitnum(in,59,23)|qq_bitnum(in,51,22)|qq_bitnum(in,43,21)|qq_bitnum(in,35,20)|
          qq_bitnum(in,27,19)|qq_bitnum(in,19,18)|qq_bitnum(in,11,17)|qq_bitnum(in, 3,16)|
          qq_bitnum(in,61,15)|qq_bitnum(in,53,14)|qq_bitnum(in,45,13)|qq_bitnum(in,37,12)|
          qq_bitnum(in,29,11)|qq_bitnum(in,21,10)|qq_bitnum(in,13, 9)|qq_bitnum(in, 5, 8)|
          qq_bitnum(in,63, 7)|qq_bitnum(in,55, 6)|qq_bitnum(in,47, 5)|qq_bitnum(in,39, 4)|
          qq_bitnum(in,31, 3)|qq_bitnum(in,23, 2)|qq_bitnum(in,15, 1)|qq_bitnum(in, 7, 0);
    *s1 = qq_bitnum(in,56,31)|qq_bitnum(in,48,30)|qq_bitnum(in,40,29)|qq_bitnum(in,32,28)|
          qq_bitnum(in,24,27)|qq_bitnum(in,16,26)|qq_bitnum(in, 8,25)|qq_bitnum(in, 0,24)|
          qq_bitnum(in,58,23)|qq_bitnum(in,50,22)|qq_bitnum(in,42,21)|qq_bitnum(in,34,20)|
          qq_bitnum(in,26,19)|qq_bitnum(in,18,18)|qq_bitnum(in,10,17)|qq_bitnum(in, 2,16)|
          qq_bitnum(in,60,15)|qq_bitnum(in,52,14)|qq_bitnum(in,44,13)|qq_bitnum(in,36,12)|
          qq_bitnum(in,28,11)|qq_bitnum(in,20,10)|qq_bitnum(in,12, 9)|qq_bitnum(in, 4, 8)|
          qq_bitnum(in,62, 7)|qq_bitnum(in,54, 6)|qq_bitnum(in,46, 5)|qq_bitnum(in,38, 4)|
          qq_bitnum(in,30, 3)|qq_bitnum(in,22, 2)|qq_bitnum(in,14, 1)|qq_bitnum(in, 6, 0);
}

static void qq_inv_perm(uint32_t s0, uint32_t s1, uint8_t out[8]) {
    out[3] = (uint8_t)(qq_bitnum_intr(s1,7,7)|qq_bitnum_intr(s0,7,6)|qq_bitnum_intr(s1,15,5)|qq_bitnum_intr(s0,15,4)|qq_bitnum_intr(s1,23,3)|qq_bitnum_intr(s0,23,2)|qq_bitnum_intr(s1,31,1)|qq_bitnum_intr(s0,31,0));
    out[2] = (uint8_t)(qq_bitnum_intr(s1,6,7)|qq_bitnum_intr(s0,6,6)|qq_bitnum_intr(s1,14,5)|qq_bitnum_intr(s0,14,4)|qq_bitnum_intr(s1,22,3)|qq_bitnum_intr(s0,22,2)|qq_bitnum_intr(s1,30,1)|qq_bitnum_intr(s0,30,0));
    out[1] = (uint8_t)(qq_bitnum_intr(s1,5,7)|qq_bitnum_intr(s0,5,6)|qq_bitnum_intr(s1,13,5)|qq_bitnum_intr(s0,13,4)|qq_bitnum_intr(s1,21,3)|qq_bitnum_intr(s0,21,2)|qq_bitnum_intr(s1,29,1)|qq_bitnum_intr(s0,29,0));
    out[0] = (uint8_t)(qq_bitnum_intr(s1,4,7)|qq_bitnum_intr(s0,4,6)|qq_bitnum_intr(s1,12,5)|qq_bitnum_intr(s0,12,4)|qq_bitnum_intr(s1,20,3)|qq_bitnum_intr(s0,20,2)|qq_bitnum_intr(s1,28,1)|qq_bitnum_intr(s0,28,0));
    out[7] = (uint8_t)(qq_bitnum_intr(s1,3,7)|qq_bitnum_intr(s0,3,6)|qq_bitnum_intr(s1,11,5)|qq_bitnum_intr(s0,11,4)|qq_bitnum_intr(s1,19,3)|qq_bitnum_intr(s0,19,2)|qq_bitnum_intr(s1,27,1)|qq_bitnum_intr(s0,27,0));
    out[6] = (uint8_t)(qq_bitnum_intr(s1,2,7)|qq_bitnum_intr(s0,2,6)|qq_bitnum_intr(s1,10,5)|qq_bitnum_intr(s0,10,4)|qq_bitnum_intr(s1,18,3)|qq_bitnum_intr(s0,18,2)|qq_bitnum_intr(s1,26,1)|qq_bitnum_intr(s0,26,0));
    out[5] = (uint8_t)(qq_bitnum_intr(s1,1,7)|qq_bitnum_intr(s0,1,6)|qq_bitnum_intr(s1, 9,5)|qq_bitnum_intr(s0, 9,4)|qq_bitnum_intr(s1,17,3)|qq_bitnum_intr(s0,17,2)|qq_bitnum_intr(s1,25,1)|qq_bitnum_intr(s0,25,0));
    out[4] = (uint8_t)(qq_bitnum_intr(s1,0,7)|qq_bitnum_intr(s0,0,6)|qq_bitnum_intr(s1, 8,5)|qq_bitnum_intr(s0, 8,4)|qq_bitnum_intr(s1,16,3)|qq_bitnum_intr(s0,16,2)|qq_bitnum_intr(s1,24,1)|qq_bitnum_intr(s0,24,0));
}

static uint32_t qq_des_f(uint32_t state, const uint8_t key[6]) {
    uint32_t t1 = qq_bitnum_intl(state,31,0) | ((state & 0xF0000000u) >> 1) |
                  qq_bitnum_intl(state,4,5)  | qq_bitnum_intl(state,3,6)  | ((state & 0x0F000000u) >> 3) |
                  qq_bitnum_intl(state,8,11) | qq_bitnum_intl(state,7,12) | ((state & 0x00F00000u) >> 5) |
                  qq_bitnum_intl(state,12,17)| qq_bitnum_intl(state,11,18)| ((state & 0x000F0000u) >> 7) |
                  qq_bitnum_intl(state,16,23);
    uint32_t t2 = qq_bitnum_intl(state,15,0) | ((state & 0x0000F000u) << 15) |
                  qq_bitnum_intl(state,20,5) | qq_bitnum_intl(state,19,6)  | ((state & 0x00000F00u) << 13) |
                  qq_bitnum_intl(state,24,11)| qq_bitnum_intl(state,23,12) | ((state & 0x000000F0u) << 11) |
                  qq_bitnum_intl(state,28,17)| qq_bitnum_intl(state,27,18) | ((state & 0x0000000Fu) << 9) |
                  qq_bitnum_intl(state,0,23);
    uint8_t lrg[6] = {
        (uint8_t)(t1 >> 24), (uint8_t)(t1 >> 16), (uint8_t)(t1 >> 8),
        (uint8_t)(t2 >> 24), (uint8_t)(t2 >> 16), (uint8_t)(t2 >> 8)
    };
    for (int i = 0; i < 6; i++) lrg[i] ^= key[i];
    uint32_t sr =
        (QQ_DES_SBOX[0][qq_sbox_bit(lrg[0] >> 2)] << 28) |
        (QQ_DES_SBOX[1][qq_sbox_bit((uint8_t)(((lrg[0] & 0x03u) << 4) | (lrg[1] >> 4)))] << 24) |
        (QQ_DES_SBOX[2][qq_sbox_bit((uint8_t)(((lrg[1] & 0x0Fu) << 2) | (lrg[2] >> 6)))] << 20) |
        (QQ_DES_SBOX[3][qq_sbox_bit((uint8_t)(lrg[2] & 0x3Fu))] << 16) |
        (QQ_DES_SBOX[4][qq_sbox_bit(lrg[3] >> 2)] << 12) |
        (QQ_DES_SBOX[5][qq_sbox_bit((uint8_t)(((lrg[3] & 0x03u) << 4) | (lrg[4] >> 4)))] << 8) |
        (QQ_DES_SBOX[6][qq_sbox_bit((uint8_t)(((lrg[4] & 0x0Fu) << 2) | (lrg[5] >> 6)))] << 4) |
         QQ_DES_SBOX[7][qq_sbox_bit((uint8_t)(lrg[5] & 0x3Fu))];
    return qq_bitnum_intl(sr,15,0)  | qq_bitnum_intl(sr,6,1)   | qq_bitnum_intl(sr,19,2)  | qq_bitnum_intl(sr,20,3)  |
           qq_bitnum_intl(sr,28,4)  | qq_bitnum_intl(sr,11,5)  | qq_bitnum_intl(sr,27,6)  | qq_bitnum_intl(sr,16,7)  |
           qq_bitnum_intl(sr,0,8)   | qq_bitnum_intl(sr,14,9)  | qq_bitnum_intl(sr,22,10) | qq_bitnum_intl(sr,25,11) |
           qq_bitnum_intl(sr,4,12)  | qq_bitnum_intl(sr,17,13) | qq_bitnum_intl(sr,30,14) | qq_bitnum_intl(sr,9,15)  |
           qq_bitnum_intl(sr,1,16)  | qq_bitnum_intl(sr,7,17)  | qq_bitnum_intl(sr,23,18) | qq_bitnum_intl(sr,13,19) |
           qq_bitnum_intl(sr,31,20) | qq_bitnum_intl(sr,26,21) | qq_bitnum_intl(sr,2,22)  | qq_bitnum_intl(sr,8,23)  |
           qq_bitnum_intl(sr,18,24) | qq_bitnum_intl(sr,12,25) | qq_bitnum_intl(sr,29,26) | qq_bitnum_intl(sr,5,27)  |
           qq_bitnum_intl(sr,21,28) | qq_bitnum_intl(sr,10,29) | qq_bitnum_intl(sr,3,30)  | qq_bitnum_intl(sr,24,31);
}

static void qq_des_crypt_block(const uint8_t in[8], const uint8_t key[16][6], uint8_t out[8]) {
    uint32_t s0 = 0, s1 = 0;
    qq_initial_perm(in, &s0, &s1);
    for (int i = 0; i < 15; i++) {
        uint32_t prev = s1;
        s1 = qq_des_f(s1, key[i]) ^ s0;
        s0 = prev;
    }
    s0 = qq_des_f(s1, key[15]) ^ s0;
    qq_inv_perm(s0, s1, out);
}

static void qq_key_schedule(const uint8_t key[8], bool decrypt, uint8_t out[16][6]) {
    uint32_t c = 0, d = 0;
    for (int i = 0; i < 28; i++) {
        c += qq_bitnum(key, QQ_KEY_PERM_C[i], (uint32_t)(31 - i));
        d += qq_bitnum(key, QQ_KEY_PERM_D[i], (uint32_t)(31 - i));
    }
    for (int i = 0; i < 16; i++) {
        uint32_t shift = QQ_KEY_RND_SHIFT[i];
        c = ((c << shift) | (c >> (28u - shift))) & 0xFFFFFFF0u;
        d = ((d << shift) | (d >> (28u - shift))) & 0xFFFFFFF0u;
        size_t togen = decrypt ? (size_t)(15 - i) : (size_t)i;
        memset(out[togen], 0, 6);
        for (int j = 0; j < 24; j++) {
            out[togen][j / 8] |= (uint8_t)qq_bitnum_intr(c, (uint32_t)QQ_KEY_COMPRESSION[j], (uint32_t)(7 - (j % 8)));
        }
        for (int j = 24; j < 48; j++) {
            out[togen][j / 8] |= (uint8_t)qq_bitnum_intr(d, (uint32_t)(QQ_KEY_COMPRESSION[j] - 27u), (uint32_t)(7 - (j % 8)));
        }
    }
}

fw_status lrc_qq_decrypt_qrc_hex(const char *hex, size_t len, char **out_xml, size_t *out_len) {
    if (!hex || !out_xml) return FW_ERR_INVALID;
    while (len > 0 && isspace((unsigned char)*hex)) { hex++; len--; }
    while (len > 0 && isspace((unsigned char)hex[len - 1])) len--;
    if (len < 16 || (len % 16) != 0) return FW_ERR_PARSE;

    fw_buf raw;
    fw_buf_init(&raw);
    if (!fw_hex_decode(&raw, hex, len)) { fw_buf_free(&raw); return FW_ERR_PARSE; }
    if (raw.len < 8 || (raw.len % 8) != 0) { fw_buf_free(&raw); return FW_ERR_PARSE; }

    uint8_t sched[3][16][6];
    qq_key_schedule(&QQ_QRC_KEY[16], true,  sched[0]);
    qq_key_schedule(&QQ_QRC_KEY[8],  false, sched[1]);
    qq_key_schedule(&QQ_QRC_KEY[0],  true,  sched[2]);

    uint8_t *plain = (uint8_t *)malloc(raw.len);
    if (!plain) { fw_buf_free(&raw); return FW_ERR_OOM; }

    for (size_t off = 0; off < raw.len; off += 8) {
        uint8_t b0[8], b1[8];
        qq_des_crypt_block((const uint8_t *)raw.data + off, sched[0], b0);
        qq_des_crypt_block(b0, sched[1], b1);
        qq_des_crypt_block(b1, sched[2], plain + off);
    }
    size_t plen = raw.len;
    fw_buf_free(&raw);

    fw_buf xml;
    fw_buf_init(&xml);
    fw_status st = fw_zlib_inflate(plain, plen, false, 2000001, &xml);
    if (st != FW_OK || xml.len == 0) {
        fw_buf_clear(&xml);
        st = fw_zlib_inflate(plain, plen, true, 2000001, &xml);
    }
    free(plain);
    if (st != FW_OK || xml.len == 0) { fw_buf_free(&xml); return st == FW_OK ? FW_ERR_PARSE : st; }

    *out_xml = fw_buf_take(&xml, out_len);
    return *out_xml ? FW_OK : FW_ERR_OOM;
}

fw_status lrc_qq_process_lyric_content(const char *xml, size_t len, char **out_qrc, size_t *out_len) {
    if (!xml || !out_qrc) return FW_ERR_INVALID;
    *out_qrc = NULL;
    const char *needle = "LyricContent=\"";
    const char *hit = NULL;
    for (size_t i = 0; i + 14 <= len; i++) {
        if (memcmp(xml + i, needle, 14) == 0) { hit = xml + i + 14; break; }
    }
    if (!hit) return FW_ERR_NOT_FOUND;

    const char *end = memchr(hit, '"', (size_t)((xml + len) - hit));
    if (!end) return FW_ERR_PARSE;

    fw_buf decoded;
    fw_buf_init(&decoded);
    fw_html_decode(&decoded, hit, (size_t)(end - hit));
    char *s = fw_buf_take(&decoded, out_len);
    if (!s || !s[0]) { free(s); return FW_ERR_NOT_FOUND; }
    *out_qrc = s;
    return FW_OK;
}
