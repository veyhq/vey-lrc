#include "lrc_ttml.h"
#include <ctype.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* --------------------------------------------------------------- memory cleanup */
void lrc_ttml_doc_info_free(lrc_ttml_doc_info *info) {
    if (!info) return;
    lrc_parsed_free(&info->parsed);
    free(info->sync_type);
    for (size_t i = 0; i < info->meta_kv_count; i++) {
        free(info->meta_kvs[i].key);
        free(info->meta_kvs[i].value);
    }
    free(info->meta_kvs);
    for (size_t i = 0; i < info->title_count; i++) free(info->titles[i]);
    free(info->titles);
    for (size_t i = 0; i < info->name_count; i++) free(info->names[i]);
    free(info->names);
    for (size_t i = 0; i < info->writer_count; i++) free(info->writers[i]);
    free(info->writers);
    memset(info, 0, sizeof(*info));
}

/* --------------------------------------------------------------- clocks */
static bool parse_finite_f64(const char *s, size_t len, double *out) {
    if (!s || len == 0 || len >= 64) return false;
    char buf[64];
    memcpy(buf, s, len);
    buf[len] = '\0';
    char *end = NULL;
    double v = strtod(buf, &end);
    if (end == buf || !isfinite(v) || v < 0.0) return false;
    while (*end && isspace((unsigned char)*end)) end++;
    if (*end != '\0') return false;
    *out = v;
    return true;
}

static bool parse_u64_strict(const char *s, size_t len, uint64_t *out) {
    if (!s || len == 0) return false;
    uint64_t v = 0;
    for (size_t i = 0; i < len; i++) {
        if (!isdigit((unsigned char)s[i])) return false;
        v = v * 10ULL + (uint64_t)(s[i] - '0');
    }
    *out = v;
    return true;
}

bool lrc_ttml_parse_clock(const char *s, size_t len, uint64_t *out_ms) {
    if (!s || !out_ms) return false;
    while (len > 0 && isspace((unsigned char)*s)) { s++; len--; }
    while (len > 0 && isspace((unsigned char)s[len - 1])) len--;
    if (len == 0) return false;

    double mul = 0.0;
    if (len >= 2 && s[len - 2] == 'm' && s[len - 1] == 's') {
        mul = 1.0; len -= 2;
    } else if (s[len - 1] == 'h') {
        mul = 3600000.0; len -= 1;
    } else if (s[len - 1] == 'm') {
        mul = 60000.0; len -= 1;
    } else if (s[len - 1] == 's') {
        mul = 1000.0; len -= 1;
    }
    while (len > 0 && isspace((unsigned char)s[len - 1])) len--;

    if (mul > 0.0) {
        double v = 0.0;
        if (!parse_finite_f64(s, len, &v)) return false;
        *out_ms = (uint64_t)llround(v * mul);
        return true;
    }

    /* Split on ':' into up to 3 parts */
    const char *p0 = s, *c1 = memchr(s, ':', len);
    if (!c1) {
        double sec = 0.0;
        if (!parse_finite_f64(s, len, &sec)) return false;
        *out_ms = (uint64_t)llround(sec * 1000.0);
        return true;
    }
    size_t l0 = (size_t)(c1 - p0);
    const char *p1 = c1 + 1;
    size_t rem1 = len - l0 - 1;
    const char *c2 = memchr(p1, ':', rem1);
    if (!c2) {
        uint64_t min = 0; double sec = 0.0;
        if (!parse_u64_strict(p0, l0, &min) || !parse_finite_f64(p1, rem1, &sec)) return false;
        *out_ms = min * 60000ULL + (uint64_t)llround(sec * 1000.0);
        return true;
    }
    size_t l1 = (size_t)(c2 - p1);
    const char *p2 = c2 + 1;
    size_t l2 = rem1 - l1 - 1;
    if (memchr(p2, ':', l2)) return false;
    uint64_t hr = 0, min = 0; double sec = 0.0;
    if (!parse_u64_strict(p0, l0, &hr) || !parse_u64_strict(p1, l1, &min) ||
        !parse_finite_f64(p2, l2, &sec)) return false;
    *out_ms = hr * 3600000ULL + min * 60000ULL + (uint64_t)llround(sec * 1000.0);
    return true;
}

void lrc_ttml_format_clock(uint64_t ms, char *buf, size_t cap) {
    if (!buf || cap == 0) return;
    uint64_t minutes = ms / 60000ULL;
    uint64_t seconds = (ms % 60000ULL) / 1000ULL;
    uint64_t millis  = ms % 1000ULL;
    if (minutes > 0) {
        snprintf(buf, cap, "%llu:%02llu.%03llu",
                 (unsigned long long)minutes,
                 (unsigned long long)seconds,
                 (unsigned long long)millis);
    } else {
        snprintf(buf, cap, "%llu.%03llus",
                 (unsigned long long)seconds,
                 (unsigned long long)millis);
    }
}

/* --------------------------------------------------------------- lightweight XML DOM */
typedef struct xml_attr {
    const char *name; /* local name (without prefix) */
    size_t      name_len;
    const char *full_name;
    size_t      full_len;
    char       *value; /* decoded */
} xml_attr;

typedef struct xml_node {
    bool             is_text;
    const char      *tag;      /* local tag name */
    size_t           tag_len;
    char            *text;     /* decoded text for text nodes */
    bool             has_space_entity;
    xml_attr        *attrs;
    size_t           attr_count;
    struct xml_node *parent;
    struct xml_node *first_child;
    struct xml_node *last_child;
    struct xml_node *next_sibling;
} xml_node;

typedef struct xml_doc {
    fw_arena *arena;
    xml_node *root;
    /* pool of decoded heap strings freed on destroy? No, arena holds everything! */
} xml_doc;

static char *decode_xml_text_arena(fw_arena *a, const char *s, size_t len, bool *had_space_ent) {
    fw_buf b;
    fw_buf_init(&b);
    if (had_space_ent) *had_space_ent = false;
    for (size_t i = 0; i < len; i++) {
        if (s[i] != '&') {
            fw_buf_putc(&b, s[i]);
            continue;
        }
        /* Handle double-encoded space entities (&amp;#x20;, &#32;, &#x20;) */
        const char *rem = s + i;
        size_t rlen = len - i;
        if (rlen >= 5 && memcmp(rem, "&#32;", 5) == 0) {
            if (had_space_ent) *had_space_ent = true;
            fw_buf_putc(&b, ' '); i += 4; continue;
        }
        if (rlen >= 6 && (memcmp(rem, "&#x20;", 6) == 0 || memcmp(rem, "&#X20;", 6) == 0)) {
            if (had_space_ent) *had_space_ent = true;
            fw_buf_putc(&b, ' '); i += 5; continue;
        }
        if (rlen >= 9 && memcmp(rem, "&amp;#32;", 9) == 0) {
            if (had_space_ent) *had_space_ent = true;
            fw_buf_putc(&b, ' '); i += 8; continue;
        }
        if (rlen >= 10 && (memcmp(rem, "&amp;#x20;", 10) == 0 || memcmp(rem, "&amp;#X20;", 10) == 0)) {
            if (had_space_ent) *had_space_ent = true;
            fw_buf_putc(&b, ' '); i += 9; continue;
        }
        const char *semi = memchr(rem, ';', rlen < 16 ? rlen : 16);
        if (semi) {
            size_t elen = (size_t)(semi - rem) + 1;
            fw_buf tmp;
            fw_buf_init(&tmp);
            fw_html_decode(&tmp, rem, elen);
            if (tmp.data && (elen != tmp.len || memcmp(tmp.data, rem, elen) != 0)) {
                fw_buf_append(&b, tmp.data, tmp.len);
                fw_buf_free(&tmp);
                i += elen - 1;
                continue;
            }
            fw_buf_free(&tmp);
        }
        fw_buf_putc(&b, '&');
    }
    char *res = fw_arena_strndup(a, b.data ? b.data : "", b.len);
    fw_buf_free(&b);
    return res;
}

static const char *local_part(const char *name, size_t len, size_t *out_len) {
    const char *colon = memchr(name, ':', len);
    if (colon) {
        size_t off = (size_t)(colon - name) + 1;
        *out_len = len - off;
        return colon + 1;
    }
    *out_len = len;
    return name;
}

static void append_child(xml_node *parent, xml_node *child) {
    child->parent = parent;
    if (!parent->first_child) {
        parent->first_child = parent->last_child = child;
    } else {
        parent->last_child->next_sibling = child;
        parent->last_child = child;
    }
}

static bool xml_parse(xml_doc *doc, const char *src, size_t len) {
    doc->arena = fw_arena_create(32768);
    if (!doc->arena) return false;
    doc->root = (xml_node *)fw_arena_alloc(doc->arena, sizeof(xml_node), 8);
    if (!doc->root) return false;
    memset(doc->root, 0, sizeof(xml_node));
    doc->root->tag = "";

    xml_node *cur = doc->root;
    size_t i = 0;
    while (i < len) {
        const char *lt = memchr(src + i, '<', len - i);
        size_t text_end = lt ? (size_t)(lt - src) : len;
        if (text_end > i && cur != doc->root) {
            bool had_sp = false;
            char *txt = decode_xml_text_arena(doc->arena, src + i, text_end - i, &had_sp);
            if (!txt) return false;
            xml_node *tn = (xml_node *)fw_arena_alloc(doc->arena, sizeof(xml_node), 8);
            if (!tn) return false;
            memset(tn, 0, sizeof(*tn));
            tn->is_text = true;
            tn->text = txt;
            tn->has_space_entity = had_sp;
            append_child(cur, tn);
        }
        if (!lt) break;
        i = text_end;

        /* Comment, PI, CDATA */
        if (i + 4 <= len && memcmp(src + i, "<!--", 4) == 0) {
            const char *end = NULL;
            for (size_t k = i + 4; k + 3 <= len; k++) {
                if (memcmp(src + k, "-->", 3) == 0) { end = src + k + 3; break; }
            }
            if (!end) return false;
            i = (size_t)(end - src);
            continue;
        }
        if (i + 9 <= len && memcmp(src + i, "<![CDATA[", 9) == 0) {
            const char *end = NULL;
            for (size_t k = i + 9; k + 3 <= len; k++) {
                if (memcmp(src + k, "]]>", 3) == 0) { end = src + k; break; }
            }
            if (!end) return false;
            size_t clen = (size_t)(end - (src + i + 9));
            if (cur != doc->root && clen > 0) {
                xml_node *tn = (xml_node *)fw_arena_alloc(doc->arena, sizeof(xml_node), 8);
                if (!tn) return false;
                memset(tn, 0, sizeof(*tn));
                tn->is_text = true;
                tn->text = fw_arena_strndup(doc->arena, src + i + 9, clen);
                append_child(cur, tn);
            }
            i = (size_t)(end - src) + 3;
            continue;
        }
        if (i + 2 <= len && (src[i + 1] == '?' || src[i + 1] == '!')) {
            const char *gt = memchr(src + i + 2, '>', len - (i + 2));
            if (!gt) return false;
            i = (size_t)(gt - src) + 1;
            continue;
        }

        /* Closing tag </...> */
        if (i + 2 <= len && src[i + 1] == '/') {
            size_t j = i + 2;
            while (j < len && src[j] != '>') j++;
            if (j >= len) return false;
            size_t nl = j - (i + 2);
            while (nl > 0 && isspace((unsigned char)src[i + 2 + nl - 1])) nl--;
            size_t loc_len = 0;
            const char *loc = local_part(src + i + 2, nl, &loc_len);
            if (cur == doc->root) return false;
            if (cur->tag_len != loc_len || memcmp(cur->tag, loc, loc_len) != 0) {
                return false;
            }
            cur = cur->parent;
            i = j + 1;
            continue;
        }

        /* Opening tag <name ... [/]> */
        size_t j = i + 1;
        while (j < len && !isspace((unsigned char)src[j]) && src[j] != '>' && src[j] != '/') j++;
        if (j == i + 1 || j >= len) return false;
        size_t raw_tlen = j - (i + 1);
        size_t loc_tlen = 0;
        const char *loc_tag = local_part(src + i + 1, raw_tlen, &loc_tlen);

        xml_node *el = (xml_node *)fw_arena_alloc(doc->arena, sizeof(xml_node), 8);
        if (!el) return false;
        memset(el, 0, sizeof(*el));
        el->tag = fw_arena_strndup(doc->arena, loc_tag, loc_tlen);
        el->tag_len = loc_tlen;

        /* Parse attributes (first count/collect in temporary stack/dynamic array) */
        xml_attr tmp_attrs[32];
        size_t nattrs = 0;
        bool self_close = false;
        while (j < len) {
            while (j < len && isspace((unsigned char)src[j])) j++;
            if (j >= len) return false;
            if (src[j] == '/') {
                if (j + 1 >= len || src[j + 1] != '>') return false;
                self_close = true;
                j += 2;
                break;
            }
            if (src[j] == '>') {
                j++;
                break;
            }
            size_t astart = j;
            while (j < len && !isspace((unsigned char)src[j]) && src[j] != '=' && src[j] != '>' && src[j] != '/') j++;
            size_t afull_len = j - astart;
            while (j < len && isspace((unsigned char)src[j])) j++;
            char *aval = NULL;
            if (j < len && src[j] == '=') {
                j++;
                while (j < len && isspace((unsigned char)src[j])) j++;
                if (j >= len) return false;
                if (src[j] == '"' || src[j] == '\'') {
                    char q = src[j++];
                    size_t vstart = j;
                    while (j < len && src[j] != q) j++;
                    if (j >= len) return false;
                    aval = decode_xml_text_arena(doc->arena, src + vstart, j - vstart, NULL);
                    j++;
                } else {
                    size_t vstart = j;
                    while (j < len && !isspace((unsigned char)src[j]) && src[j] != '>') j++;
                    aval = decode_xml_text_arena(doc->arena, src + vstart, j - vstart, NULL);
                }
            } else {
                aval = fw_arena_strdup(doc->arena, "");
            }
            if (afull_len > 0 && nattrs < 32) {
                size_t aloc_len = 0;
                const char *aloc = local_part(src + astart, afull_len, &aloc_len);
                tmp_attrs[nattrs].name = fw_arena_strndup(doc->arena, aloc, aloc_len);
                tmp_attrs[nattrs].name_len = aloc_len;
                tmp_attrs[nattrs].full_name = fw_arena_strndup(doc->arena, src + astart, afull_len);
                tmp_attrs[nattrs].full_len = afull_len;
                tmp_attrs[nattrs].value = aval;
                nattrs++;
            }
        }
        if (nattrs > 0) {
            el->attrs = (xml_attr *)fw_arena_alloc(doc->arena, nattrs * sizeof(xml_attr), 8);
            if (!el->attrs) return false;
            memcpy(el->attrs, tmp_attrs, nattrs * sizeof(xml_attr));
            el->attr_count = nattrs;
        }
        append_child(cur, el);
        if (!self_close) cur = el;
        i = j;
    }

    return cur == doc->root && doc->root->first_child != NULL;
}

static const char *node_attr(const xml_node *n, const char *local_name) {
    if (!n) return NULL;
    size_t nl = strlen(local_name);
    for (size_t i = 0; i < n->attr_count; i++) {
        if (n->attrs[i].name_len == nl && memcmp(n->attrs[i].name, local_name, nl) == 0) {
            return n->attrs[i].value;
        }
    }
    return NULL;
}

static bool tag_is(const xml_node *n, const char *name) {
    return n && !n->is_text && strcmp(n->tag, name) == 0;
}

static bool has_ancestor_tag(const xml_node *n, const char *name) {
    for (const xml_node *a = n ? n->parent : NULL; a; a = a->parent) {
        if (!a->is_text && strcmp(a->tag, name) == 0) return true;
    }
    return false;
}

static bool is_non_lyric_role(const xml_node *n) {
    for (const xml_node *a = n; a; a = a->parent) {
        if (a->is_text) continue;
        const char *r = node_attr(a, "role");
        if (r && (strstr(r, "x-translation") || strstr(r, "x-roman"))) return true;
    }
    return false;
}

static void collect_plain_text(const xml_node *n, bool skip_non_lyric, fw_buf *out) {
    if (!n) return;
    if (n->is_text) {
        if (!skip_non_lyric || !is_non_lyric_role(n->parent)) {
            fw_buf_puts(out, n->text);
        }
        return;
    }
    if (skip_non_lyric && is_non_lyric_role(n)) return;
    for (const xml_node *c = n->first_child; c; c = c->next_sibling) {
        collect_plain_text(c, skip_non_lyric, out);
    }
}

/* --------------------------------------------------------------- TTML parsing */
typedef struct agent_entry {
    char *id;
    char *name;
    char *slot;
} agent_entry;

static const char *lookup_agent_name(const agent_entry *agents, size_t n, const char *id) {
    if (!id) return NULL;
    if (id[0] == '#') id++;
    for (size_t i = 0; i < n; i++) {
        if (strcmp(agents[i].id, id) == 0) {
            return (agents[i].name && agents[i].name[0]) ? agents[i].name : agents[i].slot;
        }
    }
    return NULL;
}

static bool push_str_unique(char ***arr, size_t *count, const char *s) {
    if (!s || !s[0]) return true;
    for (size_t i = 0; i < *count; i++) {
        if (strcmp((*arr)[i], s) == 0) return true;
    }
    char **na = (char **)realloc(*arr, (*count + 1) * sizeof(char *));
    if (!na) return false;
    *arr = na;
    na[*count] = fw_strdup(s);
    if (!na[*count]) return false;
    (*count)++;
    return true;
}

static bool push_str_list(char ***arr, size_t *count, const char *s) {
    if (!s || !s[0]) return true;
    char **na = (char **)realloc(*arr, (*count + 1) * sizeof(char *));
    if (!na) return false;
    *arr = na;
    na[*count] = fw_strdup(s);
    if (!na[*count]) return false;
    (*count)++;
    return true;
}

static bool push_meta_kv(lrc_ttml_doc_info *info, const char *k, const char *v) {
    if (!k || !v) return true;
    lrc_ttml_meta_kv *na = (lrc_ttml_meta_kv *)realloc(info->meta_kvs, (info->meta_kv_count + 1) * sizeof(*na));
    if (!na) return false;
    info->meta_kvs = na;
    na[info->meta_kv_count].key = fw_strdup(k);
    na[info->meta_kv_count].value = fw_strdup(v);
    if (!na[info->meta_kv_count].key || !na[info->meta_kv_count].value) return false;
    info->meta_kv_count++;
    return true;
}

static bool span_has_timed_child_span(const xml_node *n) {
    for (const xml_node *c = n->first_child; c; c = c->next_sibling) {
        if (tag_is(c, "span") && node_attr(c, "begin") != NULL) return true;
    }
    return false;
}

static bool has_ancestor_role_bg(const xml_node *n, const xml_node *stop_at) {
    for (const xml_node *a = n; a && a != stop_at; a = a->parent) {
        if (!a->is_text) {
            const char *r = node_attr(a, "role");
            if (r && strstr(r, "x-bg")) return true;
        }
    }
    return false;
}

static void walk_p_spans(
    const xml_node *node,
    const xml_node *p_node,
    const agent_entry *agents,
    size_t agent_count,
    const char *line_agent,
    bool line_is_bg,
    lrc_line *out_line
) {
    for (const xml_node *c = node->first_child; c; c = c->next_sibling) {
        if (c->is_text) continue;
        if (tag_is(c, "span") && !is_non_lyric_role(c)) {
            if (!span_has_timed_child_span(c)) {
                const char *b_str = node_attr(c, "begin");
                uint64_t start_ms = 0;
                if (b_str && lrc_ttml_parse_clock(b_str, strlen(b_str), &start_ms)) {
                    fw_buf wb;
                    fw_buf_init(&wb);
                    collect_plain_text(c, true, &wb);
                    char *wt = wb.data ? fw_trim_inplace(wb.data) : "";
                    if (wt[0]) {
                        bool has_end = false;
                        uint64_t end_ms = 0;
                        const char *e_str = node_attr(c, "end");
                        const char *d_str = node_attr(c, "dur");
                        if (e_str && lrc_ttml_parse_clock(e_str, strlen(e_str), &end_ms)) {
                            has_end = true;
                        } else if (d_str && lrc_ttml_parse_clock(d_str, strlen(d_str), &end_ms)) {
                            end_ms = start_ms + end_ms;
                            has_end = true;
                        }
                        const char *wa = node_attr(c, "agent");
                        const char *resolved_speaker = wa ? lookup_agent_name(agents, agent_count, wa) : NULL;
                        if (!resolved_speaker) resolved_speaker = line_agent;

                        bool is_bg = line_is_bg || has_ancestor_role_bg(c, p_node);
                        const char *exp1 = node_attr(c, "explicit");
                        const char *exp2 = node_attr(c, "obscene");
                        bool is_exp = (exp1 && strcmp(exp1, "true") == 0) || (exp2 && strcmp(exp2, "true") == 0);

                        lrc_word *nw = (lrc_word *)realloc(out_line->words, (out_line->word_count + 1) * sizeof(lrc_word));
                        if (nw) {
                            out_line->words = nw;
                            lrc_word *w = &nw[out_line->word_count++];
                            memset(w, 0, sizeof(*w));
                            w->start_ms = start_ms;
                            w->has_end_ms = has_end;
                            w->end_ms = end_ms;
                            w->start_time_explicit = true;
                            w->is_background = is_bg;
                            w->is_explicit = is_exp;
                            w->speaker = resolved_speaker ? fw_strdup(resolved_speaker) : NULL;
                            w->text = fw_strdup(wt);
                        }
                    }
                    fw_buf_free(&wb);
                }
            }
            walk_p_spans(c, p_node, agents, agent_count, line_agent, line_is_bg, out_line);
        }
    }
}

static void walk_inline_aux(const xml_node *node, const xml_node *p_node, fw_buf *tr, fw_buf *rm) {
    for (const xml_node *c = node->first_child; c; c = c->next_sibling) {
        if (c->is_text) {
            for (const xml_node *a = c->parent; a && a != p_node; a = a->parent) {
                const char *r = node_attr(a, "role");
                if (r && strcmp(r, "x-translation") == 0) { fw_buf_puts(tr, c->text); break; }
                if (r && (strcmp(r, "x-roman") == 0 || strcmp(r, "x-romanization") == 0)) { fw_buf_puts(rm, c->text); break; }
            }
        } else {
            walk_inline_aux(c, p_node, tr, rm);
        }
    }
}

static void walk_doc_elements(
    const xml_node *node,
    lrc_ttml_doc_info *info,
    agent_entry **agents,
    size_t *agent_count,
    int *person_slot
) {
    if (!node || node->is_text) return;

    if (tag_is(node, "agent")) {
        const char *id = node_attr(node, "id");
        if (id && id[0]) {
            fw_buf nb;
            fw_buf_init(&nb);
            for (const xml_node *c = node->first_child; c; c = c->next_sibling) {
                if (tag_is(c, "name")) collect_plain_text(c, false, &nb);
            }
            char *trimmed = nb.data ? fw_trim_inplace(nb.data) : "";
            const char *type = node_attr(node, "type");
            char slot_buf[32];
            if (type && strcmp(type, "person") == 0) {
                (*person_slot)++;
                snprintf(slot_buf, sizeof(slot_buf), "v%d", *person_slot);
            } else {
                snprintf(slot_buf, sizeof(slot_buf), "%s", id);
            }
            agent_entry *na = (agent_entry *)realloc(*agents, (*agent_count + 1) * sizeof(agent_entry));
            if (na) {
                *agents = na;
                agent_entry *e = &na[(*agent_count)++];
                e->id = fw_strdup(id);
                e->name = trimmed[0] ? fw_strdup(trimmed) : NULL;
                e->slot = fw_strdup(slot_buf);
            }
            fw_buf_free(&nb);
        }
    }

    /* Collect metadata (mirroring Rust vey_lrc::one + ttml.rs) */
    if (tag_is(node, "title") || tag_is(node, "name") || tag_is(node, "songwriter")) {
        fw_buf tb;
        fw_buf_init(&tb);
        collect_plain_text(node, false, &tb);
        char *t = tb.data ? fw_trim_inplace(tb.data) : "";
        if (t[0]) {
            if (tag_is(node, "title")) {
                push_str_list(&info->titles, &info->title_count, t);
                if (!info->parsed.title && has_ancestor_tag(node, "metadata")) {
                    info->parsed.title = fw_strdup(t);
                }
            } else if (tag_is(node, "name")) {
                push_str_list(&info->names, &info->name_count, t);
            } else if (tag_is(node, "songwriter")) {
                push_str_list(&info->writers, &info->writer_count, t);
                push_str_unique(&info->parsed.songwriters, &info->parsed.songwriter_count, t);
            }
        }
        fw_buf_free(&tb);
    }

    if (tag_is(node, "meta")) {
        const char *k = node_attr(node, "key");
        const char *v = node_attr(node, "value");
        if (k && v) {
            push_meta_kv(info, k, v);
            if (has_ancestor_tag(node, "metadata") && v[0]) {
                if (strcmp(k, "title") == 0 && !info->parsed.title) info->parsed.title = fw_strdup(v);
                else if ((strcmp(k, "artist") == 0 || strcmp(k, "artists") == 0) && !info->parsed.artist) info->parsed.artist = fw_strdup(v);
                else if (strcmp(k, "album") == 0 && !info->parsed.album) info->parsed.album = fw_strdup(v);
                else if (strcmp(k, "songwriter") == 0 || strcmp(k, "songwriters") == 0) {
                    push_str_unique(&info->parsed.songwriters, &info->parsed.songwriter_count, v);
                }
            }
        }
    }

    if (tag_is(node, "p") && !is_non_lyric_role(node)) {
        fw_buf tb;
        fw_buf_init(&tb);
        collect_plain_text(node, true, &tb);
        char *text = tb.data ? fw_trim_inplace(tb.data) : "";
        if (text[0]) {
            const char *agent_ref = node_attr(node, "agent");
            const char *speaker = agent_ref ? lookup_agent_name(*agents, *agent_count, agent_ref) : NULL;
            const char *p_role = node_attr(node, "role");
            bool is_bg = p_role && strstr(p_role, "x-bg") != NULL;

            lrc_line line;
            memset(&line, 0, sizeof(line));
            line.text = fw_strdup(text);
            line.speaker = speaker ? fw_strdup(speaker) : NULL;
            line.is_background = is_bg;
            const char *pk = node_attr(node, "key");
            if (!pk) pk = node_attr(node, "id");
            if (pk) line.key = fw_strdup(pk);

            walk_p_spans(node, node, *agents, *agent_count, speaker, is_bg, &line);

            fw_buf tr, rm;
            fw_buf_init(&tr); fw_buf_init(&rm);
            walk_inline_aux(node, node, &tr, &rm);
            if (tr.data && tr.len > 0) line.translation = fw_strdup(fw_trim_inplace(tr.data));
            if (rm.data && rm.len > 0) line.romanization = fw_strdup(fw_trim_inplace(rm.data));
            fw_buf_free(&tr); fw_buf_free(&rm);

            const char *b_str = node_attr(node, "begin");
            uint64_t start_ms = 0;
            if (b_str && lrc_ttml_parse_clock(b_str, strlen(b_str), &start_ms)) {
                line.has_start_ms = true;
                line.start_ms = start_ms;
            } else if (line.word_count > 0) {
                line.has_start_ms = true;
                line.start_ms = line.words[0].start_ms;
            }

            const char *e_str = node_attr(node, "end");
            const char *d_str = node_attr(node, "dur");
            uint64_t end_ms = 0;
            if (e_str && lrc_ttml_parse_clock(e_str, strlen(e_str), &end_ms)) {
                line.has_end_ms = true;
                line.end_ms = end_ms;
            } else if (d_str && line.has_start_ms && lrc_ttml_parse_clock(d_str, strlen(d_str), &end_ms)) {
                line.has_end_ms = true;
                line.end_ms = line.start_ms + end_ms;
            } else if (line.word_count > 0 && line.words[line.word_count - 1].has_end_ms) {
                line.has_end_ms = true;
                line.end_ms = line.words[line.word_count - 1].end_ms;
            }

            lrc_line *nl = (lrc_line *)realloc(info->parsed.lines, (info->parsed.line_count + 1) * sizeof(lrc_line));
            if (nl) {
                info->parsed.lines = nl;
                nl[info->parsed.line_count++] = line;
            } else {
                lrc_line_free(&line);
            }
        }
        fw_buf_free(&tb);
        return;
    }

    for (const xml_node *c = node->first_child; c; c = c->next_sibling) {
        walk_doc_elements(c, info, agents, agent_count, person_slot);
    }
}

static void attach_head_translations(const xml_node *node, lrc_ttml_doc_info *info) {
    if (!node || node->is_text) return;
    if (tag_is(node, "text")) {
        bool is_tr = has_ancestor_tag(node, "translation") || has_ancestor_tag(node, "translations");
        bool is_rm = has_ancestor_tag(node, "transliteration") || has_ancestor_tag(node, "transliterations");
        if (is_tr || is_rm) {
            const char *for_key = NULL;
            const char *lang = NULL;
            for (const xml_node *a = node; a; a = a->parent) {
                if (a->is_text) continue;
                if (!for_key) for_key = node_attr(a, "for");
                if (!lang) lang = node_attr(a, "lang");
            }
            if (for_key) {
                if (!lang) lang = "und";
                fw_buf wb;
                fw_buf_init(&wb);
                collect_plain_text(node, false, &wb);
                char *words = wb.data ? fw_trim_inplace(wb.data) : "";
                for (size_t i = 0; i < info->parsed.line_count; i++) {
                    lrc_line *l = &info->parsed.lines[i];
                    if (l->key && strcmp(l->key, for_key) == 0) {
                        if (is_tr) {
                            lrc_translation *nt = (lrc_translation *)realloc(l->translations, (l->translation_count + 1) * sizeof(*nt));
                            if (nt) {
                                l->translations = nt;
                                nt[l->translation_count].lang = fw_strdup(lang);
                                nt[l->translation_count].text = fw_strdup(words);
                                l->translation_count++;
                            }
                            if (!l->translation || !l->translation[0]) {
                                free(l->translation);
                                l->translation = fw_strdup(words);
                            }
                        } else {
                            free(l->romanization);
                            l->romanization = fw_strdup(words);
                        }
                    }
                }
                fw_buf_free(&wb);
            }
        }
    }
    for (const xml_node *c = node->first_child; c; c = c->next_sibling) {
        attach_head_translations(c, info);
    }
}

fw_status lrc_ttml_parse(const char *xml, size_t len, lrc_ttml_doc_info *out) {
    if (!xml || !out) return FW_ERR_INVALID;
    memset(out, 0, sizeof(*out));
    lrc_parsed_init(&out->parsed);

    xml_doc doc;
    memset(&doc, 0, sizeof(doc));
    if (!xml_parse(&doc, xml, len)) {
        fw_arena_destroy(doc.arena);
        return FW_ERR_PARSE;
    }

    const xml_node *tt = NULL;
    for (const xml_node *c = doc.root->first_child; c; c = c->next_sibling) {
        if (!c->is_text) { tt = c; break; }
    }
    if (!tt || !tag_is(tt, "tt")) {
        fw_arena_destroy(doc.arena);
        return FW_ERR_PARSE;
    }

    const char *lang = node_attr(tt, "lang");
    if (lang && lang[0]) out->parsed.language = fw_strdup(lang);

    agent_entry *agents = NULL;
    size_t agent_count = 0;
    int person_slot = 0;
    walk_doc_elements(tt, out, &agents, &agent_count, &person_slot);
    attach_head_translations(tt, out);

    for (size_t i = 0; i < agent_count; i++) {
        free(agents[i].id);
        free(agents[i].name);
        free(agents[i].slot);
    }
    free(agents);
    fw_arena_destroy(doc.arena);

    if (out->parsed.line_count == 0) {
        lrc_ttml_doc_info_free(out);
        return FW_ERR_NOT_FOUND;
    }

    bool any_words = false, any_start = false;
    for (size_t i = 0; i < out->parsed.line_count; i++) {
        if (out->parsed.lines[i].word_count > 0) any_words = true;
        if (out->parsed.lines[i].has_start_ms) any_start = true;
    }
    out->sync_type = fw_strdup(any_words ? "richsync" : (any_start ? "synced" : "plain"));
    return out->sync_type ? FW_OK : FW_ERR_OOM;
}

/* --------------------------------------------------------------- TTML serialize */
static bool is_qrc_or_krc(const char *fmt) {
    return fmt && (strcmp(fmt, "qrc") == 0 || strcmp(fmt, "krc") == 0);
}

static uint64_t rel_to_abs(bool rel_mode, uint64_t line_start, uint64_t val, uint64_t word_start) {
    return (rel_mode && word_start < line_start) ? (line_start + val) : val;
}

fw_status lrc_ttml_to_xml(const lrc_parsed *lyrics, const char *sync_type, const char *source_format, char **out_xml, size_t *out_len) {
    if (!lyrics || !out_xml) return FW_ERR_INVALID;
    *out_xml = NULL;
    if (out_len) *out_len = 0;

    const char *timing = "None";
    if (sync_type && (strcmp(sync_type, "richsync") == 0 || strcmp(sync_type, "wordsync") == 0)) timing = "Word";
    else if (sync_type && strcmp(sync_type, "synced") == 0) timing = "Line";

    fw_buf b;
    fw_buf_init(&b);
    fw_buf_printf(&b,
        "<tt xmlns=\"http://www.w3.org/ns/ttml\" "
        "xmlns:ttm=\"http://www.w3.org/ns/ttml#metadata\" "
        "xmlns:ttp=\"http://www.w3.org/ns/ttml#parameter\" "
        "xmlns:itunes=\"http://music.apple.com/lyric-ttml-internal\" "
        "xmlns:composer=\"https://composer.betterlyrics.org/ttml\" "
        "ttp:timeBase=\"media\" itunes:timing=\"%s\">", timing);

    char **agents = NULL;
    size_t agent_count = 0;
    for (size_t i = 0; i < lyrics->line_count; i++) {
        const lrc_line *l = &lyrics->lines[i];
        if (l->speaker && l->speaker[0]) push_str_unique(&agents, &agent_count, l->speaker);
        for (size_t j = 0; j < l->word_count; j++) {
            if (l->words[j].speaker && l->words[j].speaker[0]) {
                push_str_unique(&agents, &agent_count, l->words[j].speaker);
            }
        }
    }

    if (lyrics->title || lyrics->artist || lyrics->album || agent_count > 0) {
        fw_buf_puts(&b, "<head><metadata>");
        if (lyrics->title) {
            char *t = fw_strdup(lyrics->title);
            if (t && fw_trim_inplace(t)[0]) {
                fw_buf_puts(&b, "<ttm:title>");
                fw_xml_escape(&b, lyrics->title, strlen(lyrics->title));
                fw_buf_puts(&b, "</ttm:title>");
            }
            free(t);
        }
        if (lyrics->artist) {
            char *a = fw_strdup(lyrics->artist);
            if (a && fw_trim_inplace(a)[0]) {
                fw_buf_puts(&b, "<composer:meta key=\"artists\" value=\"");
                fw_xml_escape(&b, lyrics->artist, strlen(lyrics->artist));
                fw_buf_puts(&b, "\"/>");
            }
            free(a);
        }
        if (lyrics->album) {
            char *al = fw_strdup(lyrics->album);
            if (al && fw_trim_inplace(al)[0]) {
                fw_buf_puts(&b, "<composer:meta key=\"album\" value=\"");
                fw_xml_escape(&b, lyrics->album, strlen(lyrics->album));
                fw_buf_puts(&b, "\"/>");
            }
            free(al);
        }
        for (size_t i = 0; i < agent_count; i++) {
            fw_buf_printf(&b, "<ttm:agent xml:id=\"v%zu\"><ttm:name>", i + 1);
            fw_xml_escape(&b, agents[i], strlen(agents[i]));
            fw_buf_puts(&b, "</ttm:name></ttm:agent>");
        }
        fw_buf_puts(&b, "</metadata></head>");
    }

    fw_buf_puts(&b, "<body><div>");
    bool rel_mode = is_qrc_or_krc(source_format);
    char cbuf1[32], cbuf2[32];

    for (size_t i = 0; i < lyrics->line_count; i++) {
        const lrc_line *l = &lyrics->lines[i];
        fw_buf_puts(&b, "<p");

        uint64_t inferred_end = 0;
        if (l->has_start_ms) {
            if (l->has_end_ms) {
                inferred_end = l->end_ms;
            } else if (i + 1 < lyrics->line_count && lyrics->lines[i + 1].has_start_ms &&
                       lyrics->lines[i + 1].start_ms >= l->start_ms) {
                inferred_end = lyrics->lines[i + 1].start_ms;
            } else if (l->word_count > 0 && l->words[l->word_count - 1].has_end_ms) {
                const lrc_word *lw = &l->words[l->word_count - 1];
                uint64_t abs_e = rel_to_abs(rel_mode, l->start_ms, lw->end_ms, lw->start_ms);
                inferred_end = (abs_e >= l->start_ms) ? abs_e : (l->start_ms + 3000ULL);
            } else {
                inferred_end = l->start_ms + 3000ULL;
            }
            lrc_ttml_format_clock(l->start_ms, cbuf1, sizeof(cbuf1));
            lrc_ttml_format_clock(inferred_end, cbuf2, sizeof(cbuf2));
            fw_buf_printf(&b, " begin=\"%s\" end=\"%s\"", cbuf1, cbuf2);
        }

        if (l->speaker) {
            for (size_t j = 0; j < agent_count; j++) {
                if (strcmp(agents[j], l->speaker) == 0) {
                    fw_buf_printf(&b, " ttm:agent=\"v%zu\"", j + 1);
                    break;
                }
            }
        }
        if (l->is_background) fw_buf_puts(&b, " ttm:role=\"x-bg\"");
        fw_buf_putc(&b, '>');

        if (l->word_count == 0) {
            const char *txt = l->text ? l->text : "";
            fw_xml_escape(&b, txt, strlen(txt));
        } else {
            uint64_t lstart = l->has_start_ms ? l->start_ms : 0;
            for (size_t wi = 0; wi < l->word_count; wi++) {
                if (wi > 0) fw_buf_putc(&b, ' ');
                const lrc_word *w = &l->words[wi];
                uint64_t abs_start = rel_to_abs(rel_mode, lstart, w->start_ms, w->start_ms);
                uint64_t abs_end = 0;
                if (w->has_end_ms) {
                    abs_end = rel_to_abs(rel_mode, lstart, w->end_ms, w->start_ms);
                } else if (wi + 1 < l->word_count) {
                    const lrc_word *nw = &l->words[wi + 1];
                    abs_end = rel_to_abs(rel_mode, lstart, nw->start_ms, nw->start_ms);
                } else if (l->has_end_ms && l->end_ms >= abs_start) {
                    abs_end = l->end_ms;
                } else {
                    abs_end = abs_start + 300ULL;
                }
                lrc_ttml_format_clock(abs_start, cbuf1, sizeof(cbuf1));
                lrc_ttml_format_clock(abs_end, cbuf2, sizeof(cbuf2));
                fw_buf_printf(&b, "<span begin=\"%s\" end=\"%s\"", cbuf1, cbuf2);
                if (w->is_background && !l->is_background) fw_buf_puts(&b, " ttm:role=\"x-bg\"");
                fw_buf_putc(&b, '>');
                const char *wt = w->text ? w->text : "";
                fw_xml_escape(&b, wt, strlen(wt));
                fw_buf_puts(&b, "</span>");
            }
        }
        fw_buf_puts(&b, "</p>");
    }

    fw_buf_puts(&b, "</div></body></tt>");
    for (size_t i = 0; i < agent_count; i++) free(agents[i]);
    free(agents);

    *out_xml = fw_buf_take(&b, out_len);
    return *out_xml ? FW_OK : FW_ERR_OOM;
}
