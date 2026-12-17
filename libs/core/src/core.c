#include "lrc_core.h"
#include <ctype.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* --------------------------------------------------------------- lifecycle */
void lrc_query_free(lrc_query *q) {
    if (!q) return;
    free(q->title);
    free(q->artist);
    free(q->album);
    free(q->video_id);
    free(q->isrc);
    free(q->spotify_id);
    free(q->apple_music_id);
    free(q->track_url);
    memset(q, 0, sizeof(*q));
}

bool lrc_query_clone(const lrc_query *src, lrc_query *dst) {
    if (!src || !dst) return false;
    memset(dst, 0, sizeof(*dst));
    dst->has_duration_ms = src->has_duration_ms;
    dst->duration_ms = src->duration_ms;
    dst->full = src->full;
    if (src->title)          dst->title          = fw_strdup(src->title);
    if (src->artist)         dst->artist         = fw_strdup(src->artist);
    if (src->album)          dst->album          = fw_strdup(src->album);
    if (src->video_id)       dst->video_id       = fw_strdup(src->video_id);
    if (src->isrc)           dst->isrc           = fw_strdup(src->isrc);
    if (src->spotify_id)     dst->spotify_id     = fw_strdup(src->spotify_id);
    if (src->apple_music_id) dst->apple_music_id = fw_strdup(src->apple_music_id);
    if (src->track_url)      dst->track_url      = fw_strdup(src->track_url);
    return true;
}

void lrc_track_meta_free(lrc_track_meta *m) {
    if (!m) return;
    free(m->title); free(m->artist); free(m->album);
    free(m->isrc); free(m->upc); free(m->release_date); free(m->language);
    free(m->musical_key); free(m->artwork_url); free(m->preview_url); free(m->copyright);
    for (size_t i = 0; i < m->artist_count; i++) free(m->artists[i]);
    free(m->artists);
    for (size_t i = 0; i < m->genre_count; i++) free(m->genres[i]);
    free(m->genres);
    for (size_t i = 0; i < m->songwriter_count; i++) free(m->songwriters[i]);
    free(m->songwriters);
    for (size_t i = 0; i < m->id_count; i++) { free(m->ids[i].key); free(m->ids[i].val); }
    free(m->ids);
    for (size_t i = 0; i < m->link_count; i++) { free(m->links[i].key); free(m->links[i].val); }
    free(m->links);
    memset(m, 0, sizeof(*m));
}

void lrc_alt_free(lrc_alt *a) {
    if (!a) return;
    free(a->provider); free(a->source_url); free(a->attribution);
    free(a->license); free(a->sync_type); free(a->format);
    free(a->ttml); free(a->raw); free(a->metadata_json);
    if (a->has_lyrics) lrc_parsed_free(&a->lyrics);
    memset(a, 0, sizeof(*a));
}

bool lrc_alt_clone(const lrc_alt *src, lrc_alt *dst) {
    if (!src || !dst) return false;
    memset(dst, 0, sizeof(*dst));
    dst->priority = src->priority;
    dst->has_lyrics = src->has_lyrics;
    if (src->provider)      dst->provider      = fw_strdup(src->provider);
    if (src->source_url)    dst->source_url    = fw_strdup(src->source_url);
    if (src->attribution)   dst->attribution   = fw_strdup(src->attribution);
    if (src->license)       dst->license       = fw_strdup(src->license);
    if (src->sync_type)     dst->sync_type     = fw_strdup(src->sync_type);
    if (src->format)        dst->format        = fw_strdup(src->format);
    if (src->ttml)          dst->ttml          = fw_strdup(src->ttml);
    if (src->raw)           dst->raw           = fw_strdup(src->raw);
    if (src->metadata_json) dst->metadata_json = fw_strdup(src->metadata_json);
    if (src->has_lyrics)    lrc_parsed_clone(&src->lyrics, &dst->lyrics);
    return true;
}

void lrc_alt_list_free(lrc_alt_list *list) {
    if (!list) return;
    for (size_t i = 0; i < list->count; i++) lrc_alt_free(&list->items[i]);
    free(list->items);
    list->items = NULL;
    list->count = 0;
}

bool lrc_alt_list_push(lrc_alt_list *list, lrc_alt *move_item) {
    if (!list || !move_item) return false;
    lrc_alt *na = (lrc_alt *)realloc(list->items, (list->count + 1) * sizeof(lrc_alt));
    if (!na) return false;
    list->items = na;
    na[list->count++] = *move_item;
    memset(move_item, 0, sizeof(*move_item));
    return true;
}

void lrc_response_free(lrc_response *r) {
    if (!r) return;
    lrc_query_free(&r->query);
    lrc_track_meta_free(&r->meta);
    for (size_t i = 0; i < r->priority_count; i++) {
        free(r->priority_order[i].provider);
        free(r->priority_order[i].sync_type);
    }
    free(r->priority_order);
    for (size_t i = 0; i < r->provider_count; i++) {
        free(r->providers[i].provider);
        for (size_t j = 0; j < r->providers[i].count; j++) {
            lrc_alt_free(&r->providers[i].items[j]);
        }
        free(r->providers[i].items);
    }
    free(r->providers);
    for (size_t i = 0; i < r->error_count; i++) {
        free(r->errors[i].provider);
        free(r->errors[i].message);
    }
    free(r->errors);
    memset(r, 0, sizeof(*r));
}

/* --------------------------------------------------------------- alt metadata JSON */
static yyjson_mut_doc *meta_open_mut(const lrc_alt *a, yyjson_mut_val **out_root) {
    yyjson_doc *rdoc = (a->metadata_json && a->metadata_json[0])
        ? yyjson_read(a->metadata_json, strlen(a->metadata_json), 0)
        : NULL;
    yyjson_mut_doc *mdoc = rdoc ? yyjson_doc_mut_copy(rdoc, NULL) : yyjson_mut_doc_new(NULL);
    if (rdoc) yyjson_doc_free(rdoc);
    if (!mdoc) return NULL;
    yyjson_mut_val *root = yyjson_mut_doc_get_root(mdoc);
    if (!root || !yyjson_mut_is_obj(root)) {
        root = yyjson_mut_obj(mdoc);
        yyjson_mut_doc_set_root(mdoc, root);
    }
    *out_root = root;
    return mdoc;
}

static bool meta_commit_mut(lrc_alt *a, yyjson_mut_doc *mdoc) {
    size_t len = 0;
    char *s = yyjson_mut_write(mdoc, 0, &len);
    yyjson_mut_doc_free(mdoc);
    if (!s) return false;
    free(a->metadata_json);
    a->metadata_json = s;
    return true;
}

static void meta_remove_key(yyjson_mut_val *obj, const char *key) {
    yyjson_mut_obj_remove_key(obj, key);
}

bool lrc_alt_meta_set_str(lrc_alt *a, const char *key, const char *val) {
    if (!a || !key || !val) return false;
    yyjson_mut_val *root = NULL;
    yyjson_mut_doc *mdoc = meta_open_mut(a, &root);
    if (!mdoc) return false;
    meta_remove_key(root, key);
    yyjson_mut_obj_add_strcpy(mdoc, root, key, val);
    return meta_commit_mut(a, mdoc);
}

bool lrc_alt_meta_set_u64(lrc_alt *a, const char *key, uint64_t val) {
    if (!a || !key) return false;
    yyjson_mut_val *root = NULL;
    yyjson_mut_doc *mdoc = meta_open_mut(a, &root);
    if (!mdoc) return false;
    meta_remove_key(root, key);
    yyjson_mut_obj_add_uint(mdoc, root, key, val);
    return meta_commit_mut(a, mdoc);
}

bool lrc_alt_meta_set_i64(lrc_alt *a, const char *key, int64_t val) {
    if (!a || !key) return false;
    yyjson_mut_val *root = NULL;
    yyjson_mut_doc *mdoc = meta_open_mut(a, &root);
    if (!mdoc) return false;
    meta_remove_key(root, key);
    yyjson_mut_obj_add_sint(mdoc, root, key, val);
    return meta_commit_mut(a, mdoc);
}

bool lrc_alt_meta_set_f64(lrc_alt *a, const char *key, double val) {
    if (!a || !key) return false;
    yyjson_mut_val *root = NULL;
    yyjson_mut_doc *mdoc = meta_open_mut(a, &root);
    if (!mdoc) return false;
    meta_remove_key(root, key);
    yyjson_mut_obj_add_real(mdoc, root, key, val);
    return meta_commit_mut(a, mdoc);
}

bool lrc_alt_meta_set_bool(lrc_alt *a, const char *key, bool val) {
    if (!a || !key) return false;
    yyjson_mut_val *root = NULL;
    yyjson_mut_doc *mdoc = meta_open_mut(a, &root);
    if (!mdoc) return false;
    meta_remove_key(root, key);
    yyjson_mut_obj_add_bool(mdoc, root, key, val);
    return meta_commit_mut(a, mdoc);
}

bool lrc_alt_meta_set_raw_json(lrc_alt *a, const char *key, const char *json_val) {
    if (!a || !key || !json_val) return false;
    yyjson_doc *vdoc = yyjson_read(json_val, strlen(json_val), 0);
    if (!vdoc) return false;
    yyjson_mut_val *root = NULL;
    yyjson_mut_doc *mdoc = meta_open_mut(a, &root);
    if (!mdoc) { yyjson_doc_free(vdoc); return false; }
    meta_remove_key(root, key);
    yyjson_mut_val *copied = yyjson_val_mut_copy(mdoc, yyjson_doc_get_root(vdoc));
    yyjson_doc_free(vdoc);
    if (!copied) { yyjson_mut_doc_free(mdoc); return false; }
    yyjson_mut_obj_add_val(mdoc, root, key, copied);
    return meta_commit_mut(a, mdoc);
}

bool lrc_alt_meta_set_if_missing_raw(lrc_alt *a, const char *key, const char *json_val) {
    if (!a || !key || !json_val) return false;
    if (a->metadata_json) {
        yyjson_doc *d = yyjson_read(a->metadata_json, strlen(a->metadata_json), 0);
        if (d) {
            bool has = yyjson_obj_get(yyjson_doc_get_root(d), key) != NULL;
            yyjson_doc_free(d);
            if (has) return true;
        }
    }
    return lrc_alt_meta_set_raw_json(a, key, json_val);
}

const char *lrc_alt_meta_get_str(const lrc_alt *a, const char *key, char *buf, size_t cap) {
    if (!a || !a->metadata_json || !key || !buf || cap == 0) return NULL;
    yyjson_doc *d = yyjson_read(a->metadata_json, strlen(a->metadata_json), 0);
    if (!d) return NULL;
    const char *s = fw_json_str(yyjson_doc_get_root(d), key);
    if (!s) { yyjson_doc_free(d); return NULL; }
    snprintf(buf, cap, "%s", s);
    yyjson_doc_free(d);
    return buf;
}

bool lrc_alt_meta_get_i64(const lrc_alt *a, const char *key, int64_t *out) {
    if (!a || !a->metadata_json || !key || !out) return false;
    yyjson_doc *d = yyjson_read(a->metadata_json, strlen(a->metadata_json), 0);
    if (!d) return false;
    bool ok = fw_json_i64(yyjson_doc_get_root(d), key, out);
    yyjson_doc_free(d);
    return ok;
}

bool lrc_alt_meta_get_u64(const lrc_alt *a, const char *key, uint64_t *out) {
    if (!a || !a->metadata_json || !key || !out) return false;
    yyjson_doc *d = yyjson_read(a->metadata_json, strlen(a->metadata_json), 0);
    if (!d) return false;
    bool ok = fw_json_u64(yyjson_doc_get_root(d), key, out);
    yyjson_doc_free(d);
    return ok;
}

/* --------------------------------------------------------------- utilities */
bool lrc_valid_isrc(const char *s) {
    if (!s || strlen(s) != 12) return false;
    for (int i = 0; i < 2; i++) if (!isalpha((unsigned char)s[i])) return false;
    for (int i = 2; i < 5; i++) if (!isalnum((unsigned char)s[i])) return false;
    for (int i = 5; i < 12; i++) if (!isdigit((unsigned char)s[i])) return false;
    return true;
}

bool lrc_valid_video_id(const char *s) {
    if (!s || strlen(s) != 11) return false;
    for (int i = 0; i < 11; i++) {
        char c = s[i];
        if (!isalnum((unsigned char)c) && c != '-' && c != '_') return false;
    }
    return true;
}

bool lrc_is_safe_https_url(const char *url) {
    if (!url || strncmp(url, "https://", 8) != 0) return false;
    const char *rest = url + 8;
    const char *end = rest;
    while (*end && *end != '/' && *end != '?' && *end != '#') end++;
    if (end == rest) return false;
    for (const char *p = rest; p < end; p++) if (*p == '@') return false;
    const char *colon = memchr(rest, ':', (size_t)(end - rest));
    size_t hlen = colon ? (size_t)(colon - rest) : (size_t)(end - rest);
    if (hlen == 0 || rest[0] == '[') return false;
    if (hlen == 9 && fw_strncasecmp(rest, "localhost", 9) == 0) return false;
    bool has_dot = false, all_ipv4 = true;
    for (size_t i = 0; i < hlen; i++) {
        if (rest[i] == '.') has_dot = true;
        else if (!isdigit((unsigned char)rest[i])) all_ipv4 = false;
    }
    return has_dot && !all_ipv4;
}

char *lrc_strip_parens(const char *s) {
    if (!s) return fw_strdup("");
    fw_buf b;
    fw_buf_init(&b);
    size_t len = strlen(s);
    int depth_p = 0, depth_b = 0;
    size_t i = 0;
    while (i < len) {
        uint32_t cp = 0;
        size_t adv = fw_utf8_decode(s + i, len - i, &cp);
        if (adv == 0) break;
        if (cp == '(' || cp == 0xFF08u) { depth_p++; i += adv; continue; }
        if ((cp == ')' || cp == 0xFF09u) && depth_p > 0) { depth_p--; i += adv; continue; }
        if (cp == '[' || cp == 0xFF3Bu) { depth_b++; i += adv; continue; }
        if ((cp == ']' || cp == 0xFF3Du) && depth_b > 0) { depth_b--; i += adv; continue; }
        if (depth_p == 0 && depth_b == 0) fw_buf_append(&b, s + i, adv);
        i += adv;
    }
    char *res = fw_buf_take(&b, NULL);
    fw_trim_inplace(res);
    return res;
}

static void strip_feat_suffix_inplace(char *s) {
    /* Match `(?i)\s+(?:feat\.?|ft\.?|x)\s+.+$` */
    size_t len = strlen(s);
    for (size_t i = 0; i < len; i++) {
        if (!isspace((unsigned char)s[i])) continue;
        size_t j = i;
        while (j < len && isspace((unsigned char)s[j])) j++;
        size_t kw_len = 0;
        if (j + 5 <= len && fw_strncasecmp(s + j, "feat.", 5) == 0) kw_len = 5;
        else if (j + 4 <= len && fw_strncasecmp(s + j, "feat", 4) == 0) kw_len = 4;
        else if (j + 3 <= len && fw_strncasecmp(s + j, "ft.", 3) == 0) kw_len = 3;
        else if (j + 2 <= len && fw_strncasecmp(s + j, "ft", 2) == 0) kw_len = 2;
        else if (j + 1 <= len && (s[j] == 'x' || s[j] == 'X')) kw_len = 1;
        if (kw_len > 0 && j + kw_len < len && isspace((unsigned char)s[j + kw_len])) {
            size_t k = j + kw_len;
            while (k < len && isspace((unsigned char)s[k])) k++;
            if (k < len) {
                s[i] = '\0';
                return;
            }
        }
    }
}

char *lrc_normalize(const char *s) {
    char *stripped = lrc_strip_parens(s ? s : "");
    strip_feat_suffix_inplace(stripped);
    fw_trim_inplace(stripped);

    fw_buf b;
    fw_buf_init(&b);
    size_t len = strlen(stripped);
    size_t i = 0;
    while (i < len) {
        uint32_t cp = 0;
        size_t adv = fw_utf8_decode(stripped + i, len - i, &cp);
        if (adv == 0) break;
        if (lrc_unicode_is_alnum(cp)) {
            uint32_t low[3];
            size_t n = lrc_unicode_to_lower(cp, low);
            for (size_t k = 0; k < n; k++) {
                char u[4];
                size_t ul = fw_utf8_encode(low[k], u);
                fw_buf_append(&b, u, ul);
            }
        }
        i += adv;
    }
    free(stripped);
    return fw_buf_take(&b, NULL);
}

char *lrc_normalize_folded(const char *s) {
    char *norm = lrc_normalize(s);
    if (!norm) return NULL;
    fw_buf b;
    fw_buf_init(&b);
    size_t len = strlen(norm);
    size_t i = 0;
    while (i < len) {
        uint32_t cp = 0;
        size_t adv = fw_utf8_decode(norm + i, len - i, &cp);
        if (adv == 0) break;
        uint32_t folded = lrc_fold_latin_diacritic(cp);
        char u[4];
        size_t ul = fw_utf8_encode(folded, u);
        fw_buf_append(&b, u, ul);
        i += adv;
    }
    free(norm);
    return fw_buf_take(&b, NULL);
}

const char *lrc_primary_artist(const char *artist, size_t *out_len) {
    if (!artist) { *out_len = 0; return ""; }
    size_t len = strlen(artist);
    const char *sep = artist + len;
    for (size_t i = 0; i < len; ) {
        if (artist[i] == ',' || artist[i] == '&' || artist[i] == '/' || artist[i] == ';') {
            sep = artist + i;
            break;
        }
        if (i + 3 <= len && (uint8_t)artist[i] == 0xE3 && (uint8_t)artist[i + 1] == 0x80 && (uint8_t)artist[i + 2] == 0x81) {
            sep = artist + i; /* 、 U+3001 */
            break;
        }
        i++;
    }
    const char *s = artist;
    while (s < sep && isspace((unsigned char)*s)) s++;
    while (sep > s && isspace((unsigned char)sep[-1])) sep--;
    if (s == sep) {
        s = artist;
        sep = artist + len;
        while (s < sep && isspace((unsigned char)*s)) s++;
        while (sep > s && isspace((unsigned char)sep[-1])) sep--;
    }
    *out_len = (size_t)(sep - s);
    return s;
}

/* --------------------------------------------------------------- version tokens & identity_title */
static const char *VERSION_TOKENS[] = {
    "live","remix","remaster","remastered","acoustic","instrumental","karaoke",
    "sped","slowed","nightcore","extended","unplugged","orchestral","reprise","demo","cover"
};

typedef struct str_set {
    char **items;
    size_t count;
} str_set;

static void str_set_free(str_set *s) {
    for (size_t i = 0; i < s->count; i++) free(s->items[i]);
    free(s->items);
    s->items = NULL;
    s->count = 0;
}

static void str_set_insert(str_set *s, const char *tok) {
    for (size_t i = 0; i < s->count; i++) {
        if (strcmp(s->items[i], tok) == 0) return;
    }
    char **ni = (char **)realloc(s->items, (s->count + 1) * sizeof(char *));
    if (!ni) return;
    s->items = ni;
    s->items[s->count++] = fw_strdup(tok);
}

static int cmp_cstr_ptr(const void *a, const void *b) {
    return strcmp(*(const char *const *)a, *(const char *const *)b);
}

static void collect_version_tokens(const char *title, str_set *out) {
    memset(out, 0, sizeof(*out));
    if (!title || !title[0]) return;
    char **words = NULL;
    size_t wcount = 0;
    if (!lrc_tokenize_words(title, strlen(title), &words, &wcount)) return;
    for (size_t i = 0; i + 1 < wcount; i++) {
        if ((strcmp(words[i], "sped") == 0 && strcmp(words[i + 1], "up") == 0) ||
            (strcmp(words[i], "radio") == 0 && strcmp(words[i + 1], "edit") == 0)) {
            char pair[32];
            snprintf(pair, sizeof(pair), "%s %s", words[i], words[i + 1]);
            str_set_insert(out, pair);
        }
    }
    for (size_t i = 0; i < wcount; i++) {
        for (size_t k = 0; k < sizeof(VERSION_TOKENS) / sizeof(VERSION_TOKENS[0]); k++) {
            if (strcmp(words[i], VERSION_TOKENS[k]) == 0) {
                str_set_insert(out, words[i]);
            }
        }
    }
    lrc_free_tokens(words, wcount);
    if (out->count > 1) qsort(out->items, out->count, sizeof(char *), cmp_cstr_ptr);
}

static bool str_sets_equal(const str_set *a, const str_set *b) {
    if (a->count != b->count) return false;
    for (size_t i = 0; i < a->count; i++) {
        if (strcmp(a->items[i], b->items[i]) != 0) return false;
    }
    return true;
}

static bool str_set_all_remaster(const str_set *s) {
    for (size_t i = 0; i < s->count; i++) {
        if (strcmp(s->items[i], "remaster") != 0 && strcmp(s->items[i], "remastered") != 0) return false;
    }
    return true;
}

char *lrc_identity_title(const char *title) {
    if (!title) return fw_strdup("");
    size_t blen = strlen(title);
    /* Check trailing " - Remastered ..." */
    for (size_t i = blen; i >= 3; i--) {
        if (memcmp(title + i - 3, " - ", 3) == 0) {
            str_set toks;
            collect_version_tokens(title + i, &toks);
            bool drop = (toks.count > 0 && str_set_all_remaster(&toks));
            str_set_free(&toks);
            if (drop) blen = i - 3;
            break;
        }
    }
    fw_buf out, seg;
    fw_buf_init(&out);
    fw_buf_init(&seg);
    int depth = 0;
    size_t i = 0;
    while (i < blen) {
        uint32_t cp = 0;
        size_t adv = fw_utf8_decode(title + i, blen - i, &cp);
        if (adv == 0) break;
        if (cp == '(' || cp == '[' || cp == 0xFF08u) {
            depth++;
            fw_buf_append(&seg, title + i, adv);
        } else if ((cp == ')' || cp == ']' || cp == 0xFF09u) && depth > 0) {
            fw_buf_append(&seg, title + i, adv);
            depth--;
            if (depth == 0) {
                str_set toks;
                collect_version_tokens(seg.data ? seg.data : "", &toks);
                if (!str_set_all_remaster(&toks)) fw_buf_append(&out, seg.data, seg.len);
                str_set_free(&toks);
                fw_buf_clear(&seg);
            }
        } else if (depth > 0) {
            fw_buf_append(&seg, title + i, adv);
        } else {
            fw_buf_append(&out, title + i, adv);
        }
        i += adv;
    }
    if (depth > 0 && seg.len > 0) fw_buf_append(&out, seg.data, seg.len);
    fw_buf_free(&seg);
    return fw_buf_take(&out, NULL);
}

/* --------------------------------------------------------------- parse_track_url */
bool lrc_parse_track_url(const char *url, char **out_service, char **out_id) {
    if (!url || !out_service || !out_id) return false;
    *out_service = NULL;
    *out_id = NULL;
    const char *scheme = strstr(url, "://");
    if (!scheme) return false;
    const char *after = scheme + 3;
    const char *rest = after;
    while (*rest && *rest != '/' && *rest != '?' && *rest != '#') rest++;
    const char *at = memchr(after, '@', (size_t)(rest - after));
    const char *hstart = at ? (at + 1) : after;
    const char *colon = memchr(hstart, ':', (size_t)(rest - hstart));
    const char *hend = colon ? colon : rest;
    char host[128];
    size_t hlen = (size_t)(hend - hstart);
    if (hlen == 0 || hlen >= sizeof(host)) return false;
    for (size_t i = 0; i < hlen; i++) host[i] = (char)tolower((unsigned char)hstart[i]);
    host[hlen] = '\0';

    const char *hash = strchr(rest, '#');
    size_t rlen = hash ? (size_t)(hash - rest) : strlen(rest);
    const char *qmark = memchr(rest, '?', rlen);
    const char *path = rest;
    size_t plen = qmark ? (size_t)(qmark - rest) : rlen;
    const char *qstr = qmark ? (qmark + 1) : "";
    size_t qlen = qmark ? (rlen - plen - 1) : 0;

    /* Split path segments */
    char segs[16][256];
    size_t nsegs = 0;
    size_t p = 0;
    while (p < plen && nsegs < 16) {
        while (p < plen && path[p] == '/') p++;
        size_t s = p;
        while (p < plen && path[p] != '/') p++;
        if (p > s) {
            size_t sl = (p - s < 255) ? (p - s) : 255;
            memcpy(segs[nsegs], path + s, sl);
            segs[nsegs][sl] = '\0';
            nsegs++;
        }
    }

    char qv[256] = {0};
    #define FIND_QPARAM(k) do { \
        qv[0] = '\0'; \
        size_t kl = strlen(k), qi = 0; \
        while (qi < qlen) { \
            size_t qs = qi; \
            while (qi < qlen && qstr[qi] != '&') qi++; \
            size_t pl = qi - qs; \
            if (pl > kl + 1 && memcmp(qstr + qs, k, kl) == 0 && qstr[qs + kl] == '=') { \
                size_t vl = pl - kl - 1; if (vl >= sizeof(qv)) vl = sizeof(qv) - 1; \
                memcpy(qv, qstr + qs + kl + 1, vl); qv[vl] = '\0'; break; \
            } \
            if (qi < qlen) qi++; \
        } \
    } while (0)

    const char *svc = NULL;
    char idbuf[260] = {0};

    if (strcmp(host, "youtu.be") == 0) {
        svc = "youtube";
        if (nsegs >= 1) snprintf(idbuf, sizeof(idbuf), "%s", segs[0]);
    } else if (strcmp(host, "youtube.com") == 0 || strcmp(host, "www.youtube.com") == 0 ||
               strcmp(host, "m.youtube.com") == 0 || strcmp(host, "music.youtube.com") == 0) {
        svc = "youtube";
        FIND_QPARAM("v");
        if (qv[0]) snprintf(idbuf, sizeof(idbuf), "%s", qv);
        else {
            for (size_t i = 0; i + 1 < nsegs; i++) {
                if (strcmp(segs[i], "embed") == 0 || strcmp(segs[i], "shorts") == 0 || strcmp(segs[i], "live") == 0) {
                    snprintf(idbuf, sizeof(idbuf), "%s", segs[i + 1]);
                    break;
                }
            }
        }
    } else if (strcmp(host, "open.spotify.com") == 0) {
        svc = "spotify";
        for (size_t i = 0; i + 1 < nsegs; i++) {
            if (strcmp(segs[i], "track") == 0) { snprintf(idbuf, sizeof(idbuf), "%s", segs[i + 1]); break; }
        }
    } else if (strcmp(host, "music.apple.com") == 0) {
        svc = "apple_music";
        FIND_QPARAM("i");
        bool ok = qv[0] != '\0';
        for (size_t i = 0; ok && qv[i]; i++) if (!isdigit((unsigned char)qv[i])) ok = false;
        if (ok) snprintf(idbuf, sizeof(idbuf), "%s", qv);
        else if (nsegs > 0) {
            const char *last = segs[nsegs - 1];
            bool all_d = last[0] != '\0';
            for (size_t i = 0; all_d && last[i]; i++) if (!isdigit((unsigned char)last[i])) all_d = false;
            if (all_d) snprintf(idbuf, sizeof(idbuf), "%s", last);
        }
    } else if (strcmp(host, "tidal.com") == 0 || strcmp(host, "listen.tidal.com") == 0) {
        svc = "tidal";
        for (size_t i = 0; i + 1 < nsegs; i++) {
            if (strcmp(segs[i], "track") == 0) { snprintf(idbuf, sizeof(idbuf), "%s", segs[i + 1]); break; }
        }
    } else if (strcmp(host, "deezer.com") == 0 || strcmp(host, "www.deezer.com") == 0) {
        svc = "deezer";
        for (size_t i = 0; i + 1 < nsegs; i++) {
            if (strcmp(segs[i], "track") == 0) { snprintf(idbuf, sizeof(idbuf), "%s", segs[i + 1]); break; }
        }
    } else if (strcmp(host, "soundcloud.com") == 0 || strcmp(host, "www.soundcloud.com") == 0) {
        svc = "soundcloud";
        const char *p0 = path; size_t l0 = plen;
        while (l0 > 0 && *p0 == '/') { p0++; l0--; }
        while (l0 > 0 && p0[l0 - 1] == '/') l0--;
        if (l0 < sizeof(idbuf)) { memcpy(idbuf, p0, l0); idbuf[l0] = '\0'; }
    } else if (strcmp(host, "music.amazon.com") == 0 || strcmp(host, "amazon.com") == 0) {
        svc = "amazon_music";
        FIND_QPARAM("trackAsin");
        if (qv[0]) snprintf(idbuf, sizeof(idbuf), "%s", qv);
        else {
            for (size_t i = 0; i < nsegs; i++) {
                if (strncmp(segs[i], "B0", 2) == 0) { snprintf(idbuf, sizeof(idbuf), "%s", segs[i]); break; }
            }
        }
    }
    #undef FIND_QPARAM

    if (!svc || !idbuf[0] || strlen(idbuf) > 256) return false;
    for (size_t i = 0; idbuf[i]; i++) {
        char c = idbuf[i];
        if (!isalnum((unsigned char)c) && c != '-' && c != '_' && c != '/') return false;
    }
    *out_service = fw_strdup(svc);
    *out_id = fw_strdup(idbuf);
    return *out_service && *out_id;
}

bool lrc_track_meta_push_unique(char ***arr, size_t *count, const char *val) {
    if (!val) return true;
    char *copy = fw_strdup(val);
    if (!copy) return false;
    char *tr = fw_trim_inplace(copy);
    if (!tr[0]) { free(copy); return true; }
    char *norm = lrc_normalize(tr);
    for (size_t i = 0; i < *count; i++) {
        char *en = lrc_normalize((*arr)[i]);
        bool same = en && norm && strcmp(en, norm) == 0;
        free(en);
        if (same) { free(norm); free(copy); return true; }
    }
    free(norm);
    char **na = (char **)realloc(*arr, (*count + 1) * sizeof(char *));
    if (!na) { free(copy); return false; }
    *arr = na;
    na[*count] = fw_strdup(tr);
    free(copy);
    (*count)++;
    return true;
}

void lrc_track_meta_set_kv(lrc_kv_str **arr, size_t *count, const char *k, const char *v, bool overwrite) {
    if (!k || !v || !v[0]) return;
    for (size_t i = 0; i < *count; i++) {
        if (strcmp((*arr)[i].key, k) == 0) {
            if (overwrite) { free((*arr)[i].val); (*arr)[i].val = fw_strdup(v); }
            return;
        }
    }
    lrc_kv_str *na = (lrc_kv_str *)realloc(*arr, (*count + 1) * sizeof(lrc_kv_str));
    if (!na) return;
    *arr = na;
    na[*count].key = fw_strdup(k);
    na[*count].val = fw_strdup(v);
    (*count)++;
}

/* --------------------------------------------------------------- catalog / priority */
const char *lrc_license_for(const char *p) {
    if (!p) return "upstream terms apply; redistribution and ML training rights unverified";
    if (strcmp(p, "lrc.red") == 0) return "lrc.red states API access; lyric-specific redistribution/training terms not established";
    if (strcmp(p, "azlyrics") == 0) return "copyrighted lyrics; access and redistribution restrictions apply";
    if (strcmp(p, "lyrics.ovh") == 0) return "lyrics.ovh aggregates Musixmatch/community text; upstream terms apply, rights unverified";
    if (strcmp(p, "qqmusic") == 0 || strcmp(p, "qqmusic-translation") == 0 || strcmp(p, "qqmusic-romanization") == 0)
        return "QQ Music terms apply; redistribution/training rights not established";
    if (strcmp(p, "lrclib") == 0) return "service is open/free; individual lyric rights and attribution remain with contributors";
    if (strcmp(p, "spotify") == 0) return "AMLL TTML Database (CC0) community timing; Spotify/Musixmatch lyric rights remain with rights holders";
    if (strcmp(p, "deezer") == 0) return "Deezer terms apply; licence/copyright metadata retained per track, redistribution rights unverified";
    if (strcmp(p, "binimum") == 0) return "source record/license metadata must be checked; no blanket redistribution/training grant";
    if (strcmp(p, "unison") == 0) return "Unison license and attribution vary by contribution; preserve record metadata";
    if (strcmp(p, "apple music") == 0) return "Apple Music terms apply; lyrics are Apple/Musixmatch content, redistribution/training rights unverified";
    return "upstream terms apply; redistribution and ML training rights unverified";
}

const char *lrc_provider_url(const char *p) {
    if (!p) return "";
    if (strcmp(p, "lrclib") == 0) return "https://lrclib.net/";
    if (strcmp(p, "binimum") == 0) return "https://lyrics-api.binimum.org/";
    if (strcmp(p, "lrc.red") == 0) return "https://lrc.red/";
    if (strcmp(p, "unison") == 0) return "https://unison.betterlyrics.org/";
    if (strcmp(p, "apple music") == 0) return "https://music.apple.com/";
    if (strcmp(p, "youtube music") == 0) return "https://music.youtube.com/";
    if (strcmp(p, "spotify") == 0) return "https://open.spotify.com/";
    if (strcmp(p, "deezer") == 0) return "https://www.deezer.com/";
    if (strcmp(p, "qqmusic") == 0 || strcmp(p, "qqmusic-translation") == 0 || strcmp(p, "qqmusic-romanization") == 0)
        return "https://y.qq.com/";
    if (strcmp(p, "azlyrics") == 0) return "https://www.azlyrics.com/";
    if (strcmp(p, "lyrics.ovh") == 0) return "https://lyrics.ovh/";
    return "";
}

static uint32_t sync_priority_base(const char *sync) {
    if (!sync) return 0;
    if (strcmp(sync, "richsync") == 0) return 75000000u;
    if (strcmp(sync, "wordsync") == 0) return 50000000u;
    if (strcmp(sync, "synced") == 0)   return 25000000u;
    return 0;
}

uint32_t lrc_provider_priority_base(const char *p) {
    if (!p) return 500000u;
    if (strcmp(p, "youtube music") == 0)        return 20000000u;
    if (strcmp(p, "unison") == 0)               return 18000000u;
    if (strcmp(p, "apple music") == 0)          return 16000000u;
    if (strcmp(p, "binimum") == 0)              return 15000000u;
    if (strcmp(p, "spotify") == 0)              return 14000000u;
    if (strcmp(p, "qqmusic") == 0)              return 12000000u;
    if (strcmp(p, "lrclib") == 0)               return 9000000u;
    if (strcmp(p, "kugou") == 0)                return 6000000u;
    if (strcmp(p, "deezer") == 0)               return 5000000u;
    if (strcmp(p, "qqmusic-romanization") == 0) return 4000000u;
    if (strcmp(p, "qqmusic-translation") == 0)  return 3000000u;
    if (strcmp(p, "lyrics.ovh") == 0)           return 2000000u;
    if (strcmp(p, "azlyrics") == 0)             return 1000000u;
    return 500000u;
}

uint8_t lrc_sync_rank(const char *sync) {
    if (!sync) return 3;
    if (strcmp(sync, "richsync") == 0) return 0;
    if (strcmp(sync, "wordsync") == 0) return 1;
    if (strcmp(sync, "synced") == 0)   return 2;
    return 3;
}

uint32_t lrc_compute_priority(const lrc_alt *item) {
    uint32_t type_base = sync_priority_base(item->sync_type);
    uint32_t prov_base = lrc_provider_priority_base(item->provider);
    uint64_t confidence = 50;
    int64_t vote = 0;

    if (item->metadata_json) {
        yyjson_doc *d = yyjson_read(item->metadata_json, strlen(item->metadata_json), 0);
        if (d) {
            yyjson_val *r = yyjson_doc_get_root(d);
            uint64_t u = 0;
            if (fw_json_u64(r, "match_confidence", &u)) confidence = u;
            int64_t v = 0;
            if (fw_json_i64(r, "userVote", &v) || fw_json_i64(r, "effectiveScore", &v)) vote = v;
            yyjson_doc_free(d);
        }
    }
    if (confidence > 100) confidence = 100;
    if (vote < -100) vote = -100;
    if (vote > 1000) vote = 1000;
    uint32_t vote_bonus = (uint32_t)((vote + 100) * 200);

    uint32_t richness_bonus = 0;
    if (item->has_lyrics) {
        uint32_t timed_words = 0, has_speakers = 0, has_bg = 0;
        for (size_t i = 0; i < item->lyrics.line_count; i++) {
            const lrc_line *l = &item->lyrics.lines[i];
            if (l->word_count > 0) timed_words++;
            if (l->speaker && l->speaker[0]) has_speakers = 1;
            if (l->is_background) has_bg = 1;
            for (size_t j = 0; j < l->word_count; j++) {
                if (l->words[j].is_background) has_bg = 1;
            }
        }
        if (timed_words > 200) timed_words = 200;
        richness_bonus = timed_words * 500u + has_speakers * 50000u + has_bg * 50000u;
    }
    uint32_t tie = (uint32_t)(confidence * 5000u + vote_bonus + richness_bonus);
    if (tie > 999999u) tie = 999999u;
    uint32_t sum = type_base + prov_base + tie;
    return sum > 99999999u ? 99999999u : sum;
}

char *lrc_provider_catalog_json(void) {
    return fw_strdup(
        "{\"providers\":["
        "{\"id\":\"unison\",\"priority_weight\":18000000,\"origin\":\"https://unison.betterlyrics.org/lyrics, /lyrics/variants/{videoId}, and /lyrics/search\",\"formats\":[\"TTML with line/word/syllable sync, singer/agent and background-vocal metadata; best-match variant selected\"],\"auth\":\"None (public lookup without API key or JWT)\",\"rate_limit\":\"No published numeric quota verified; bounded candidate lookup\",\"license\":\"Per-contribution metadata/attribution retained; no blanket redistribution or training grant verified\"},"
        "{\"id\":\"binimum\",\"priority_weight\":15000000,\"origin\":\"https://lyrics-api.binimum.org/ and https://lrc.red/\",\"formats\":[\"TTML (line/word/syllable, singers, backing vocals) converted from TTML or LRC\"],\"auth\":\"None\",\"rate_limit\":\"API docs warn that limits apply; exact quota unspecified\",\"license\":\"No blanket reuse, redistribution, or ML training rights confirmed\"},"
        "{\"id\":\"qqmusic\",\"priority_weight\":12000000,\"origin\":\"https://c.y.qq.com/soso/fcgi-bin/client_search_cp and https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg\",\"formats\":[\"QRC/timed lyrics, LRC, translation and romanization fields when available\"],\"auth\":\"None (legacy web endpoints; not an official developer API)\",\"rate_limit\":\"No numeric public quota found; no bulk scraping\",\"license\":\"QQ Music terms and lyric rights apply; redistribution/training permission unverified\"},"
        "{\"id\":\"lrclib\",\"priority_weight\":9000000,\"origin\":\"https://lrclib.net/api/get, /api/get/{id}, and /api/search\",\"formats\":[\"Lyricsfile YAML (word-sync converted to TTML)\",\"LRC\",\"plain\"],\"auth\":\"None\",\"rate_limit\":\"~45-90 req/min anonymous; identify client via User-Agent and honor Retry-After\",\"license\":\"Server source is MIT; this does not grant rights to user-submitted lyrics\"},"
        "{\"id\":\"kugou\",\"priority_weight\":6000000,\"origin\":\"https://mobileservice.kugou.com/api/v3/search/song and https://lyrics.kugou.com/search,/download\",\"formats\":[\"LRC returned by public download endpoint; word timing if source provides ELRC\"],\"auth\":\"None\",\"rate_limit\":\"No public quota verified; sequential low-volume requests\",\"license\":\"Kugou terms/source rights apply; no blanket redistribution or training grant\"},"
        "{\"id\":\"azlyrics\",\"priority_weight\":1000000,\"origin\":\"https://www.azlyrics.com/\",\"formats\":[\"HTML/plain lyrics\"],\"auth\":\"None (standalone /api/v1/azlyrics route; refuses CAPTCHA bypass)\",\"rate_limit\":\"No public quota; automated access may be restricted\",\"license\":\"Copyrighted lyrics; redistribution/training rights not granted\"},"
        "{\"id\":\"apple music\",\"priority_weight\":16000000,\"origin\":\"https://amp-api.music.apple.com/v1/catalog/{storefront}/songs/{id}/syllable-lyrics (fallback /lyrics), web token scraped from music.apple.com; keyless fallback AMLL TTML Database am-lyrics/{appleId}.ttml\",\"formats\":[\"TTML with syllable/word timing (extend=ttmlLocalizations)\"],\"auth\":\"Web-player dev token scraped from music.apple.com for search; amp lyrics endpoints require a subscriber media-user-token via VEY_APPLE_MUSIC_USER_TOKEN (404 without it) — AMLL fallback needs no token\",\"rate_limit\":\"No published numeric quota verified; token cached in-process, single lyrics fetch per lookup\",\"license\":\"Apple Music terms apply (AMLL files CC0); no redistribution or ML training grant verified\"},"
        "{\"id\":\"spotify\",\"priority_weight\":14000000,\"origin\":\"https://raw.githubusercontent.com/amll-dev/amll-ttml-db/refs/heads/main/spotify-lyrics/{spotifyId}.ttml\",\"formats\":[\"TTML word-timed (community AMLL database, CC0)\"],\"auth\":\"None (keyless); direct Spotify color-lyrics requires an account token and is not used\",\"rate_limit\":\"GitHub rawusercontent fair-use; single fetch per lookup, only when query carries a Spotify id\",\"license\":\"AMLL files CC0; Spotify/Musixmatch lyric rights remain with rights holders\"},"
        "{\"id\":\"deezer\",\"priority_weight\":5000000,\"origin\":\"https://api.deezer.com/search/track (public search) + https://pipe.deezer.com/api GraphQL GetLyrics (LyricsPlus port)\",\"formats\":[\"word-by-word ms timings, synchronized lines, plain text\"],\"auth\":\"Lyrics GraphQL requires a JWT renewed from an arl/refresh-token cookie in VEY_DEEZER_ARL; silent no-op without it\",\"rate_limit\":\"Public search quota unverified; low volume only\",\"license\":\"Deezer terms apply; per-track licence/copyright metadata retained\"},"
        "{\"id\":\"lyrics.ovh\",\"priority_weight\":2000000,\"origin\":\"https://api.lyrics.ovh/v1/{artist}/{title}\",\"formats\":[\"plain text only\"],\"auth\":\"None (public read-only API)\",\"rate_limit\":\"No published numeric quota verified; single request per lookup, title/artist providers wave only\",\"license\":\"Aggregated community/Musixmatch text; no redistribution or ML training grant verified\"},"
        "{\"id\":\"binilink\",\"origin\":\"https://link.binimum.org/api/v1/\",\"formats\":[],\"auth\":\"None\",\"purpose\":\"Track-ID/ISRC linking; not a lyrics provider\"}"
        "]}"
    );
}

/* --------------------------------------------------------------- lrc_one */
bool lrc_one(const char *provider, const char *raw, const char *title, const char *artist, const char *album, lrc_alt_list *out) {
    if (!provider || !raw || !out) return false;
    lrc_parse_result pr;
    if (lrc_parse_any(raw, strlen(raw), &pr) != FW_OK) return false;

    lrc_alt alt;
    memset(&alt, 0, sizeof(alt));
    alt.provider = fw_strdup(provider);
    alt.source_url = fw_strdup(lrc_provider_url(provider));
    alt.attribution = fw_strdup(provider);
    alt.license = fw_strdup(lrc_license_for(provider));
    alt.sync_type = fw_strdup(pr.sync_type);
    alt.format = fw_strdup("ttml");
    alt.raw = fw_strdup(raw);

    lrc_parsed lyrics;
    lrc_parsed_init(&lyrics);
    lrc_parsed_clone(&pr.ttml_info.parsed, &lyrics);
    if (title)  { free(lyrics.title);  lyrics.title  = fw_strdup(title); }
    if (artist) { free(lyrics.artist); lyrics.artist = fw_strdup(artist); }
    if (album)  { free(lyrics.album);  lyrics.album  = fw_strdup(album); }

    if (strcmp(pr.format, "ttml") == 0) {
        alt.ttml = fw_strdup(raw);
    } else {
        lrc_ttml_to_xml(&lyrics, pr.sync_type, pr.format, &alt.ttml, NULL);
    }
    alt.has_lyrics = true;
    alt.lyrics = lyrics;

    /* Populate metadata map */
    yyjson_mut_doc *mdoc = yyjson_mut_doc_new(NULL);
    yyjson_mut_val *mroot = yyjson_mut_obj(mdoc);
    yyjson_mut_doc_set_root(mdoc, mroot);
    yyjson_mut_obj_add_strcpy(mdoc, mroot, "source_format", pr.format);
    if (pr.yaml_lang) yyjson_mut_obj_add_strcpy(mdoc, mroot, "language", pr.yaml_lang);
    if (strcmp(pr.format, "ttml") == 0) {
        if (pr.ttml_info.title_count > 0) {
            yyjson_mut_val *arr = yyjson_mut_arr(mdoc);
            for (size_t i = 0; i < pr.ttml_info.title_count; i++) yyjson_mut_arr_add_strcpy(mdoc, arr, pr.ttml_info.titles[i]);
            yyjson_mut_obj_add_val(mdoc, mroot, "title", arr);
        }
        if (pr.ttml_info.name_count > 0) {
            yyjson_mut_val *arr = yyjson_mut_arr(mdoc);
            for (size_t i = 0; i < pr.ttml_info.name_count; i++) yyjson_mut_arr_add_strcpy(mdoc, arr, pr.ttml_info.names[i]);
            yyjson_mut_obj_add_val(mdoc, mroot, "name", arr);
        }
        if (pr.ttml_info.writer_count > 0) {
            yyjson_mut_val *arr = yyjson_mut_arr(mdoc);
            for (size_t i = 0; i < pr.ttml_info.writer_count; i++) yyjson_mut_arr_add_strcpy(mdoc, arr, pr.ttml_info.writers[i]);
            yyjson_mut_obj_add_val(mdoc, mroot, "songwriter", arr);
        }
        for (size_t i = 0; i < pr.ttml_info.meta_kv_count; i++) {
            meta_remove_key(mroot, pr.ttml_info.meta_kvs[i].key);
            yyjson_mut_obj_add_strcpy(mdoc, mroot, pr.ttml_info.meta_kvs[i].key, pr.ttml_info.meta_kvs[i].value);
        }
    }
    alt.metadata_json = yyjson_mut_write(mdoc, 0, NULL);
    yyjson_mut_doc_free(mdoc);
    lrc_parse_result_free(&pr);

    alt.priority = lrc_compute_priority(&alt);
    lrc_alt_list_push(out, &alt);
    return true;
}

/* --------------------------------------------------------------- dedup & validation */
typedef struct richness_key {
    uint8_t  cls;
    uint64_t word_lines;
    uint64_t timed_lines;
    uint8_t  inv_sync;
} richness_key;

static richness_key item_richness(const lrc_alt *item) {
    richness_key r = { 0, 0, 0, 0 };
    if (!item->has_lyrics) return r;
    for (size_t i = 0; i < item->lyrics.line_count; i++) {
        if (item->lyrics.lines[i].word_count > 0) r.word_lines++;
        if (item->lyrics.lines[i].has_start_ms) r.timed_lines++;
    }
    r.cls = r.word_lines > 0 ? 2 : (r.timed_lines > 0 ? 1 : 0);
    r.inv_sync = (uint8_t)(3u - lrc_sync_rank(item->sync_type));
    return r;
}

typedef struct indexed_alt {
    size_t  orig_idx;
    lrc_alt item;
    char   *key;
} indexed_alt;

static int cmp_richness_desc(const void *pa, const void *pb) {
    const indexed_alt *a = (const indexed_alt *)pa;
    const indexed_alt *b = (const indexed_alt *)pb;
    richness_key ra = item_richness(&a->item);
    richness_key rb = item_richness(&b->item);
    if (rb.cls != ra.cls) return (rb.cls > ra.cls) ? 1 : -1;
    if (rb.word_lines != ra.word_lines) return (rb.word_lines > ra.word_lines) ? 1 : -1;
    if (rb.timed_lines != ra.timed_lines) return (rb.timed_lines > ra.timed_lines) ? 1 : -1;
    if (rb.inv_sync != ra.inv_sync) return (rb.inv_sync > ra.inv_sync) ? 1 : -1;
    if (a->orig_idx != b->orig_idx) return (a->orig_idx < b->orig_idx) ? -1 : 1;
    return 0;
}

static int cmp_orig_asc(const void *pa, const void *pb) {
    const indexed_alt *a = (const indexed_alt *)pa;
    const indexed_alt *b = (const indexed_alt *)pb;
    if (a->orig_idx != b->orig_idx) return (a->orig_idx < b->orig_idx) ? -1 : 1;
    return 0;
}

static char *dedup_text_key(const lrc_alt *item, bool full) {
    if (!item->has_lyrics) return fw_strdup("");
    if (full) {
        char *plain = lrc_parsed_plain_text(&item->lyrics);
        char *norm = lrc_normalize_lyrics_text(plain ? plain : "", plain ? strlen(plain) : 0);
        free(plain);
        return norm ? norm : fw_strdup("");
    }
    fw_buf b;
    fw_buf_init(&b);
    for (size_t i = 0; i < item->lyrics.line_count; i++) {
        if (i > 0) fw_buf_putc(&b, '\n');
        char *n = lrc_normalize(item->lyrics.lines[i].text ? item->lyrics.lines[i].text : "");
        if (n) { fw_buf_puts(&b, n); free(n); }
    }
    return fw_buf_take(&b, NULL);
}

static void merge_dup_metadata(lrc_alt *existing, const lrc_alt *dup) {
    yyjson_mut_val *eroot = NULL;
    yyjson_mut_doc *edoc = meta_open_mut(existing, &eroot);
    if (!edoc) return;

    yyjson_mut_val *srcs = yyjson_mut_obj_get(eroot, "duplicate_sources");
    if (!srcs || !yyjson_mut_is_arr(srcs)) {
        meta_remove_key(eroot, "duplicate_sources");
        srcs = yyjson_mut_arr(edoc);
        yyjson_mut_obj_add_val(edoc, eroot, "duplicate_sources", srcs);
    }
    yyjson_mut_val *entry = yyjson_mut_obj(edoc);
    yyjson_mut_obj_add_strcpy(edoc, entry, "provider", dup->provider ? dup->provider : "");
    yyjson_mut_obj_add_strcpy(edoc, entry, "source_url", dup->source_url ? dup->source_url : "");
    yyjson_mut_obj_add_strcpy(edoc, entry, "attribution", dup->attribution ? dup->attribution : "");
    yyjson_mut_obj_add_strcpy(edoc, entry, "format", dup->format ? dup->format : "");
    yyjson_mut_obj_add_strcpy(edoc, entry, "sync_type", dup->sync_type ? dup->sync_type : "");
    yyjson_mut_arr_append(srcs, entry);

    if (dup->metadata_json) {
        yyjson_doc *ddoc = yyjson_read(dup->metadata_json, strlen(dup->metadata_json), 0);
        if (ddoc) {
            yyjson_val *droot = yyjson_doc_get_root(ddoc);
            yyjson_obj_iter it = yyjson_obj_iter_with(droot);
            yyjson_val *k, *v;
            while ((k = yyjson_obj_iter_next(&it)) != NULL) {
                v = yyjson_obj_iter_get_val(k);
                const char *ks = yyjson_get_str(k);
                if (ks && !yyjson_mut_obj_get(eroot, ks)) {
                    yyjson_mut_val *kc = yyjson_mut_strcpy(edoc, ks);
                    yyjson_mut_val *vc = yyjson_val_mut_copy(edoc, v);
                    if (kc && vc) yyjson_mut_obj_add(eroot, kc, vc);
                }
            }
            yyjson_doc_free(ddoc);
        }
    }

    yyjson_mut_val *dc = yyjson_mut_obj_get(eroot, "duplicate_count");
    uint64_t cnt = (dc && yyjson_mut_is_uint(dc)) ? (yyjson_mut_get_uint(dc) + 1ULL) : 2ULL;
    meta_remove_key(eroot, "duplicate_count");
    yyjson_mut_obj_add_uint(edoc, eroot, "duplicate_count", cnt);
    meta_commit_mut(existing, edoc);
}

void lrc_deduplicate(lrc_alt_list *alts, bool full) {
    if (!alts || alts->count == 0) return;
    size_t n = alts->count;
    indexed_alt *arr = (indexed_alt *)calloc(n, sizeof(indexed_alt));
    if (!arr) return;
    for (size_t i = 0; i < n; i++) {
        arr[i].orig_idx = i;
        arr[i].item = alts->items[i];
    }
    free(alts->items);
    alts->items = NULL;
    alts->count = 0;

    qsort(arr, n, sizeof(indexed_alt), cmp_richness_desc);

    indexed_alt *merged = (indexed_alt *)calloc(n, sizeof(indexed_alt));
    size_t mcount = 0;
    for (size_t i = 0; i < n; i++) {
        char *key = dedup_text_key(&arr[i].item, full);
        if (!key || !key[0]) {
            free(key);
            merged[mcount].orig_idx = arr[i].orig_idx;
            merged[mcount].item = arr[i].item;
            merged[mcount].key = fw_strdup("");
            mcount++;
            continue;
        }
        bool found = false;
        for (size_t j = 0; j < mcount; j++) {
            if (merged[j].key[0] &&
                strcmp(merged[j].item.provider ? merged[j].item.provider : "",
                       arr[i].item.provider ? arr[i].item.provider : "") == 0 &&
                strcmp(merged[j].key, key) == 0) {
                merge_dup_metadata(&merged[j].item, &arr[i].item);
                lrc_alt_free(&arr[i].item);
                free(key);
                found = true;
                break;
            }
        }
        if (!found) {
            lrc_alt_meta_set_u64(&arr[i].item, "duplicate_count", 1);
            merged[mcount].orig_idx = arr[i].orig_idx;
            merged[mcount].item = arr[i].item;
            merged[mcount].key = key;
            mcount++;
        }
    }
    free(arr);

    qsort(merged, mcount, sizeof(indexed_alt), cmp_orig_asc);
    for (size_t i = 0; i < mcount; i++) {
        lrc_alt_list_push(alts, &merged[i].item);
        free(merged[i].key);
    }
    free(merged);
}

/* --------------------------------------------------------------- candidate validation */
static bool is_derivative_provider(const char *p) {
    if (!p) return false;
    return fw_strcasestr(p, "translation") != NULL || fw_strcasestr(p, "romanization") != NULL;
}

static bool has_lyric_words(const char *text) {
    if (!text || !text[0]) return false;
    char **toks = NULL;
    size_t n = 0;
    lrc_tokenize_words(text, strlen(text), &toks, &n);
    lrc_free_tokens(toks, n);
    return n > 0;
}

static void claimed_identity(const lrc_alt *item, char **out_t, char **out_a, char **out_al) {
    *out_t = NULL; *out_a = NULL; *out_al = NULL;
    if (item->has_lyrics) {
        if (item->lyrics.title)  *out_t  = fw_strdup(item->lyrics.title);
        if (item->lyrics.artist) *out_a  = fw_strdup(item->lyrics.artist);
        if (item->lyrics.album)  *out_al = fw_strdup(item->lyrics.album);
    }
    if (!item->metadata_json) return;
    yyjson_doc *d = yyjson_read(item->metadata_json, strlen(item->metadata_json), 0);
    if (!d) return;
    yyjson_val *r = yyjson_doc_get_root(d);
    if (!*out_t) {
        const char *s = fw_json_str(r, "song");
        if (!s) s = fw_json_str(r, "name");
        if (!s) s = fw_json_str(r, "title");
        if (s) *out_t = fw_strdup(s);
    }
    if (!*out_a) {
        const char *s = fw_json_str(r, "artist");
        if (!s) s = fw_json_str(r, "artists");
        if (s) *out_a = fw_strdup(s);
    }
    if (!*out_al) {
        const char *s = fw_json_str(r, "album");
        if (s) *out_al = fw_strdup(s);
    }
    yyjson_doc_free(d);
}

static bool has_non_ws(const char *s) {
    if (!s) return false;
    while (*s) { if (!isspace((unsigned char)*s)) return true; s++; }
    return false;
}

static bool starts_with_str(const char *s, const char *p) {
    return s && p && p[0] && strncmp(s, p, strlen(p)) == 0;
}

static bool alt_matches_track(const lrc_alt *item, const lrc_query *q, const lrc_track_meta *m) {
    char *ct = NULL, *ca = NULL, *cal = NULL;
    claimed_identity(item, &ct, &ca, &cal);

    const char *tt = (m && m->title) ? m->title : (q->title ? q->title : "");
    const char *ta = (m && m->artist) ? m->artist : (q->artist ? q->artist : "");
    const char *tal = (m && m->album) ? m->album : q->album;

    bool ok = true;
    if (has_non_ws(ct) && has_non_ws(tt)) {
        char *ict = lrc_identity_title(ct);
        char *itt = lrc_identity_title(tt);
        char *nct = lrc_normalize_folded(ict);
        char *ntt = lrc_normalize_folded(itt);
        if (!nct || !ntt || strcmp(nct, ntt) != 0) ok = false;
        if (ok) {
            str_set s1, s2;
            collect_version_tokens(ict, &s1);
            collect_version_tokens(itt, &s2);
            if (!str_sets_equal(&s1, &s2)) ok = false;
            str_set_free(&s1); str_set_free(&s2);
        }
        free(ict); free(itt); free(nct); free(ntt);
    }
    if (ok && has_non_ws(ca) && has_non_ws(ta)) {
        char *nca = lrc_normalize_folded(ca);
        char *nta = lrc_normalize_folded(ta);
        if (!nca || !nta || !(strcmp(nca, nta) == 0 || starts_with_str(nca, nta) || starts_with_str(nta, nca))) {
            ok = false;
        }
        free(nca); free(nta);
    }
    if (ok && q->album && has_non_ws(cal) && has_non_ws(tal)) {
        char *ncal = lrc_normalize_folded(cal);
        char *ntal = lrc_normalize_folded(tal);
        char *nttn = lrc_normalize_folded(tt);
        char s1[256] = {0}, s2[256] = {0};
        if (nttn && nttn[0]) {
            snprintf(s1, sizeof(s1), "%ssingle", nttn);
            snprintf(s2, sizeof(s2), "%sep", nttn);
        }
        bool single_match = nttn && nttn[0] &&
            ((strcmp(ncal, nttn) == 0 || strcmp(ncal, s1) == 0 || strcmp(ncal, s2) == 0) ||
             (strcmp(ntal, nttn) == 0 || strcmp(ntal, s1) == 0 || strcmp(ntal, s2) == 0));
        if (!single_match && !(strcmp(ncal, ntal) == 0 || starts_with_str(ncal, ntal) || starts_with_str(ntal, ncal))) {
            ok = false;
        }
        if (ok && !single_match) {
            str_set st1, st2;
            collect_version_tokens(cal, &st1);
            collect_version_tokens(tal, &st2);
            if (!str_sets_equal(&st1, &st2)) ok = false;
            str_set_free(&st1); str_set_free(&st2);
        }
        free(ncal); free(ntal); free(nttn);
    }
    free(ct); free(ca); free(cal);
    return ok;
}

static uint32_t reference_rank(const lrc_alt *item, const lrc_query *q) {
    const char *p = item->provider ? item->provider : "";
    bool video_match = false, isrc_match = false;
    if (q->video_id && q->video_id[0]) {
        char m1[160], m2[160], vbuf[160];
        snprintf(m1, sizeof(m1), "?v=%s", q->video_id);
        snprintf(m2, sizeof(m2), "video=%s", q->video_id);
        const char *mv = lrc_alt_meta_get_str(item, "videoId", vbuf, sizeof(vbuf));
        if ((mv && strcmp(mv, q->video_id) == 0) ||
            (item->source_url && (strstr(item->source_url, m1) || strstr(item->source_url, m2)))) {
            video_match = true;
        }
    }
    if (q->isrc && q->isrc[0]) {
        char ibuf[64];
        const char *mi = lrc_alt_meta_get_str(item, "isrc", ibuf, sizeof(ibuf));
        if (mi && fw_strcasecmp(mi, q->isrc) == 0) isrc_match = true;
    }
    if (fw_strcasecmp(p, "youtube music") == 0 || fw_strcasecmp(p, "youtube-music") == 0 ||
        fw_strcasecmp(p, "ytmusic") == 0 || fw_strcasecmp(p, "youtube") == 0) return 0;
    if (fw_strcasecmp(p, "unison") == 0 && video_match) return 1;
    if (fw_strcasecmp(p, "unison") == 0 && isrc_match)  return 2;
    if (fw_strcasecmp(p, "musixmatch") == 0) return 3;
    if (fw_strcasecmp(p, "apple music") == 0 || fw_strcasecmp(p, "applemusic") == 0) return 4;
    if (fw_strcasecmp(p, "netease") == 0 || fw_strcasecmp(p, "music163") == 0) return 5;
    if (fw_strcasecmp(p, "kugou") == 0)   return 6;
    if (fw_strcasecmp(p, "binimum") == 0) return 7;
    if (fw_strcasecmp(p, "qqmusic") == 0) return 8;
    if (fw_strcasecmp(p, "lrclib") == 0)  return 9;
    if (fw_strcasecmp(p, "unison") == 0)  return 10;
    if (fw_strcasecmp(p, "azlyrics") == 0)return 11;
    return 12;
}

static void annotate_validation(lrc_alt *item, bool verified, bool has_metrics,
                                double acc, double sim, const char *ref_prov, const char *grade) {
    char *ct = NULL, *ca = NULL, *cal = NULL;
    claimed_identity(item, &ct, &ca, &cal);

    yyjson_mut_val *root = NULL;
    yyjson_mut_doc *mdoc = meta_open_mut(item, &root);
    if (mdoc) {
        if (ct && !yyjson_mut_obj_get(root, "track_title"))  yyjson_mut_obj_add_strcpy(mdoc, root, "track_title", ct);
        if (ca && !yyjson_mut_obj_get(root, "track_artist")) yyjson_mut_obj_add_strcpy(mdoc, root, "track_artist", ca);
        if (cal && !yyjson_mut_obj_get(root, "track_album")) yyjson_mut_obj_add_strcpy(mdoc, root, "track_album", cal);
        meta_remove_key(root, "verified");
        yyjson_mut_obj_add_bool(mdoc, root, "verified", verified);
        meta_remove_key(root, "validation_grade");
        yyjson_mut_obj_add_strcpy(mdoc, root, "validation_grade", grade);
        if (has_metrics) {
            meta_remove_key(root, "word_accuracy");
            yyjson_mut_obj_add_real(mdoc, root, "word_accuracy", acc);
            meta_remove_key(root, "sequence_similarity");
            yyjson_mut_obj_add_real(mdoc, root, "sequence_similarity", sim);
        }
        if (ref_prov) {
            meta_remove_key(root, "reference_provider");
            yyjson_mut_obj_add_strcpy(mdoc, root, "reference_provider", ref_prov);
        }
        meta_commit_mut(item, mdoc);
    }
    free(ct); free(ca); free(cal);
}

static char *prov_hash_key(const char *provider, const char *norm_text) {
    uint64_t h = fw_fnv1a64(norm_text, strlen(norm_text));
    fw_buf b;
    fw_buf_init(&b);
    fw_buf_printf(&b, "%s|%016llx", provider ? provider : "", (unsigned long long)h);
    return fw_buf_take(&b, NULL);
}

void lrc_apply_candidate_validation(lrc_alt_list *alts, const lrc_query *q, const lrc_track_meta *m) {
    if (!alts || alts->count == 0) return;

    size_t ref_idx = SIZE_MAX;
    uint32_t best_rr = UINT32_MAX, best_pri = 0;
    for (size_t i = 0; i < alts->count; i++) {
        lrc_alt *it = &alts->items[i];
        if (is_derivative_provider(it->provider)) continue;
        char *txt = it->has_lyrics ? lrc_parsed_plain_text(&it->lyrics) : fw_strdup("");
        bool hw = has_lyric_words(txt);
        free(txt);
        if (!hw || !alt_matches_track(it, q, m)) continue;
        uint32_t rr = reference_rank(it, q);
        if (ref_idx == SIZE_MAX || rr < best_rr || (rr == best_rr && it->priority > best_pri)) {
            ref_idx = i;
            best_rr = rr;
            best_pri = it->priority;
        }
    }

    fw_map seen;
    fw_map_init(&seen);

    if (ref_idx == SIZE_MAX) {
        lrc_alt_list kept = {0};
        for (size_t i = 0; i < alts->count; i++) {
            char *txt = alts->items[i].has_lyrics ? lrc_parsed_plain_text(&alts->items[i].lyrics) : fw_strdup("");
            bool hw = has_lyric_words(txt);
            if (hw) {
                char *norm = lrc_normalize_lyrics_text(txt, strlen(txt));
                char *k = prov_hash_key(alts->items[i].provider, norm ? norm : "");
                if (!fw_map_get(&seen, k, strlen(k))) {
                    fw_map_set(&seen, k, strlen(k), (void *)1);
                    annotate_validation(&alts->items[i], false, false, 0, 0, NULL, "unverified");
                    lrc_alt_list_push(&kept, &alts->items[i]);
                } else {
                    lrc_alt_free(&alts->items[i]);
                }
                free(norm); free(k);
            } else {
                lrc_alt_free(&alts->items[i]);
            }
            free(txt);
        }
        free(alts->items);
        *alts = kept;
        fw_map_free(&seen);
        return;
    }

    char *ref_text = alts->items[ref_idx].has_lyrics ? lrc_parsed_plain_text(&alts->items[ref_idx].lyrics) : fw_strdup("");
    char *ref_prov = fw_strdup(alts->items[ref_idx].provider);
    char *ref_norm = lrc_normalize_lyrics_text(ref_text, strlen(ref_text));
    char *ref_key  = prov_hash_key(ref_prov, ref_norm ? ref_norm : "");
    fw_map_set(&seen, ref_key, strlen(ref_key), (void *)1);
    free(ref_norm); free(ref_key);

    lrc_alt_list kept = {0};
    for (size_t i = 0; i < alts->count; i++) {
        lrc_alt *it = &alts->items[i];
        if (i == ref_idx) {
            annotate_validation(it, true, true, 100.0, 100.0, ref_prov, lrc_grade_str(LRC_GRADE_EXCELLENT));
            lrc_alt_list_push(&kept, it);
            continue;
        }
        char *txt = it->has_lyrics ? lrc_parsed_plain_text(&it->lyrics) : fw_strdup("");
        if (!has_lyric_words(txt)) {
            free(txt); lrc_alt_free(it); continue;
        }
        if (is_derivative_provider(it->provider)) {
            char *norm = lrc_normalize_lyrics_text(txt, strlen(txt));
            char *k = prov_hash_key(it->provider, norm ? norm : "");
            if (!fw_map_get(&seen, k, strlen(k))) {
                fw_map_set(&seen, k, strlen(k), (void *)1);
                annotate_validation(it, false, false, 0, 0, NULL, "unverified");
                lrc_alt_list_push(&kept, it);
            } else {
                lrc_alt_free(it);
            }
            free(norm); free(k); free(txt);
            continue;
        }
        if (!alt_matches_track(it, q, m)) {
            free(txt); lrc_alt_free(it); continue;
        }
        lrc_validation_result vr;
        lrc_validate_lyrics_candidate(ref_text, strlen(ref_text), txt, strlen(txt), &vr);
        free(txt);
        if (!vr.accepted) {
            lrc_validation_result_free(&vr);
            lrc_alt_free(it);
            continue;
        }
        char *k = prov_hash_key(it->provider, vr.normalized_candidate ? vr.normalized_candidate : "");
        if (!fw_map_get(&seen, k, strlen(k))) {
            fw_map_set(&seen, k, strlen(k), (void *)1);
            annotate_validation(it, true, true, vr.word_accuracy, vr.sequence_similarity, ref_prov, lrc_grade_str(vr.grade));
            lrc_alt_list_push(&kept, it);
        } else {
            lrc_alt_free(it);
        }
        free(k);
        lrc_validation_result_free(&vr);
    }
    free(ref_text); free(ref_prov);
    free(alts->items);
    *alts = kept;
    fw_map_free(&seen);
}

/* --------------------------------------------------------------- finalize response */
static void collect_meta_from_alts(const lrc_alt_list *alts, lrc_track_meta *meta) {
    for (size_t i = 0; i < alts->count; i++) {
        const lrc_alt *a = &alts->items[i];
        if (!a->metadata_json) continue;
        yyjson_doc *d = yyjson_read(a->metadata_json, strlen(a->metadata_json), 0);
        if (!d) continue;
        yyjson_val *r = yyjson_doc_get_root(d);
        if (!meta->language) {
            const char *lang = fw_json_str(r, "language");
            if (lang && lang[0]) meta->language = fw_strdup(lang);
        }
        yyjson_val *writers = yyjson_obj_get(r, "songwriters");
        if (writers && yyjson_is_arr(writers)) {
            size_t idx, max; yyjson_val *w;
            yyjson_arr_foreach(writers, idx, max, w) {
                const char *ws = yyjson_get_str(w);
                if (ws) lrc_track_meta_push_unique(&meta->songwriters, &meta->songwriter_count, ws);
            }
        }
        yyjson_val *writer = yyjson_obj_get(r, "songwriter");
        if (writer && yyjson_is_str(writer)) {
            lrc_track_meta_push_unique(&meta->songwriters, &meta->songwriter_count, yyjson_get_str(writer));
        } else if (writer && yyjson_is_arr(writer)) {
            size_t idx, max; yyjson_val *w;
            yyjson_arr_foreach(writer, idx, max, w) {
                const char *ws = yyjson_get_str(w);
                if (ws) lrc_track_meta_push_unique(&meta->songwriters, &meta->songwriter_count, ws);
            }
        }
        yyjson_doc_free(d);
    }
}

static void clean_alt_metadata(lrc_alt *a) {
    if (!a->metadata_json) return;
    yyjson_mut_val *root = NULL;
    yyjson_mut_doc *mdoc = meta_open_mut(a, &root);
    if (!mdoc) return;
    static const char *DROP[] = {
        "duplicate_count","duplicate_sources","file_url","lrc_red_sync","timing_type",
        "title","name","song","artist","artists","album"
    };
    for (size_t i = 0; i < sizeof(DROP) / sizeof(DROP[0]); i++) meta_remove_key(root, DROP[i]);

    yyjson_mut_val *sub = yyjson_mut_obj_get(root, "submitter");
    if (sub && yyjson_mut_is_obj(sub)) {
        yyjson_mut_val *kid = yyjson_mut_obj_get(sub, "keyId");
        const char *ks = kid ? yyjson_mut_get_str(kid) : NULL;
        if (ks && !yyjson_mut_obj_get(root, "submitter_key_id")) {
            yyjson_mut_obj_add_strcpy(mdoc, root, "submitter_key_id", ks);
        }
        yyjson_mut_val *dn = yyjson_mut_obj_get(sub, "displayName");
        const char *ds = dn ? yyjson_mut_get_str(dn) : NULL;
        if (ds) {
            char *dcopy = fw_strdup(ds);
            meta_remove_key(root, "submitter");
            if (dcopy) {
                yyjson_mut_obj_add_strcpy(mdoc, root, "submitter", dcopy);
                free(dcopy);
            }
        }
    }
    meta_commit_mut(a, mdoc);
}

static int cmp_alt_pri_desc(const void *pa, const void *pb) {
    const lrc_alt *a = (const lrc_alt *)pa;
    const lrc_alt *b = (const lrc_alt *)pb;
    if (b->priority != a->priority) return (b->priority > a->priority) ? 1 : -1;
    return 0;
}

static int cmp_pri_entry_desc(const void *pa, const void *pb) {
    const lrc_priority_entry *a = (const lrc_priority_entry *)pa;
    const lrc_priority_entry *b = (const lrc_priority_entry *)pb;
    if (b->priority != a->priority) return (b->priority > a->priority) ? 1 : -1;
    return 0;
}

static int cmp_group_name(const void *pa, const void *pb) {
    const lrc_provider_group *a = (const lrc_provider_group *)pa;
    const lrc_provider_group *b = (const lrc_provider_group *)pb;
    return strcmp(a->provider, b->provider);
}

static void clone_track_meta(const lrc_track_meta *src, lrc_track_meta *dst) {
    memset(dst, 0, sizeof(*dst));
    if (!src) return;
    if (src->title)        dst->title        = fw_strdup(src->title);
    if (src->artist)       dst->artist       = fw_strdup(src->artist);
    if (src->album)        dst->album        = fw_strdup(src->album);
    dst->has_duration_ms = src->has_duration_ms; dst->duration_ms = src->duration_ms;
    if (src->isrc)         dst->isrc         = fw_strdup(src->isrc);
    if (src->upc)          dst->upc          = fw_strdup(src->upc);
    if (src->release_date) dst->release_date = fw_strdup(src->release_date);
    if (src->language)     dst->language     = fw_strdup(src->language);
    dst->has_explicit = src->has_explicit; dst->explicit_flag = src->explicit_flag;
    dst->has_bpm = src->has_bpm; dst->bpm = src->bpm;
    if (src->musical_key)  dst->musical_key  = fw_strdup(src->musical_key);
    dst->has_track_number = src->has_track_number; dst->track_number = src->track_number;
    dst->has_disc_number  = src->has_disc_number;  dst->disc_number  = src->disc_number;
    if (src->artwork_url)  dst->artwork_url  = fw_strdup(src->artwork_url);
    if (src->preview_url)  dst->preview_url  = fw_strdup(src->preview_url);
    if (src->copyright)    dst->copyright    = fw_strdup(src->copyright);
    for (size_t i = 0; i < src->artist_count; i++) lrc_track_meta_push_unique(&dst->artists, &dst->artist_count, src->artists[i]);
    for (size_t i = 0; i < src->genre_count; i++) lrc_track_meta_push_unique(&dst->genres, &dst->genre_count, src->genres[i]);
    for (size_t i = 0; i < src->songwriter_count; i++) lrc_track_meta_push_unique(&dst->songwriters, &dst->songwriter_count, src->songwriters[i]);
    for (size_t i = 0; i < src->id_count; i++) lrc_track_meta_set_kv(&dst->ids, &dst->id_count, src->ids[i].key, src->ids[i].val, true);
    for (size_t i = 0; i < src->link_count; i++) lrc_track_meta_set_kv(&dst->links, &dst->link_count, src->links[i].key, src->links[i].val, true);
}

void lrc_finalize_response(const lrc_query *q, const lrc_track_meta *m, lrc_alt_list *alts,
                           const lrc_provider_error *errs, size_t err_count, lrc_response *out) {
    memset(out, 0, sizeof(*out));
    lrc_query_clone(q, &out->query);
    clone_track_meta(m, &out->meta);
    collect_meta_from_alts(alts, &out->meta);

    for (size_t i = 0; i < alts->count; i++) {
        alts->items[i].priority = lrc_compute_priority(&alts->items[i]);
    }
    if (alts->count > 1) qsort(alts->items, alts->count, sizeof(lrc_alt), cmp_alt_pri_desc);
    lrc_deduplicate(alts, q->full);
    lrc_apply_candidate_validation(alts, &out->query, &out->meta);
    lrc_deduplicate(alts, q->full);

    for (size_t i = 0; i < alts->count; i++) {
        lrc_alt *it = &alts->items[i];
        it->priority = lrc_compute_priority(it);
        if (!q->full) {
            if (it->has_lyrics) { lrc_parsed_free(&it->lyrics); it->has_lyrics = false; }
            free(it->raw); it->raw = NULL;
            clean_alt_metadata(it);
        }
        const char *p = it->provider ? it->provider : "";
        lrc_provider_group *grp = NULL;
        for (size_t g = 0; g < out->provider_count; g++) {
            if (strcmp(out->providers[g].provider, p) == 0) { grp = &out->providers[g]; break; }
        }
        if (!grp) {
            lrc_provider_group *ng = (lrc_provider_group *)realloc(out->providers, (out->provider_count + 1) * sizeof(*ng));
            if (!ng) continue;
            out->providers = ng;
            grp = &out->providers[out->provider_count++];
            memset(grp, 0, sizeof(*grp));
            grp->provider = fw_strdup(p);
        }
        lrc_alt *ni = (lrc_alt *)realloc(grp->items, (grp->count + 1) * sizeof(lrc_alt));
        if (ni) {
            grp->items = ni;
            ni[grp->count++] = *it;
            memset(it, 0, sizeof(*it));
        }
    }
    free(alts->items);
    alts->items = NULL; alts->count = 0;

    if (out->provider_count > 1) qsort(out->providers, out->provider_count, sizeof(lrc_provider_group), cmp_group_name);
    out->priority_order = (lrc_priority_entry *)calloc(out->provider_count ? out->provider_count : 1, sizeof(lrc_priority_entry));
    for (size_t g = 0; g < out->provider_count; g++) {
        if (out->providers[g].count > 1) {
            qsort(out->providers[g].items, out->providers[g].count, sizeof(lrc_alt), cmp_alt_pri_desc);
        }
        if (out->providers[g].count > 0) {
            out->priority_order[out->priority_count].provider = fw_strdup(out->providers[g].items[0].provider);
            out->priority_order[out->priority_count].sync_type = fw_strdup(out->providers[g].items[0].sync_type);
            out->priority_order[out->priority_count].priority = out->providers[g].items[0].priority;
            out->priority_count++;
        }
    }
    if (out->priority_count > 1) qsort(out->priority_order, out->priority_count, sizeof(lrc_priority_entry), cmp_pri_entry_desc);

    if (err_count > 0 && errs) {
        out->errors = (lrc_provider_error *)calloc(err_count, sizeof(lrc_provider_error));
        if (out->errors) {
            for (size_t i = 0; i < err_count; i++) {
                out->errors[i].provider = fw_strdup(errs[i].provider ? errs[i].provider : "");
                out->errors[i].message  = fw_strdup(errs[i].message  ? errs[i].message  : "");
            }
            out->error_count = err_count;
        }
    }
}

/* --------------------------------------------------------------- JSON Serde */
static yyjson_mut_val *parsed_to_json(yyjson_mut_doc *doc, const lrc_parsed *p) {
    yyjson_mut_val *obj = yyjson_mut_obj(doc);
    if (p->title)  yyjson_mut_obj_add_strcpy(doc, obj, "title", p->title);   else yyjson_mut_obj_add_null(doc, obj, "title");
    if (p->artist) yyjson_mut_obj_add_strcpy(doc, obj, "artist", p->artist); else yyjson_mut_obj_add_null(doc, obj, "artist");
    if (p->album)  yyjson_mut_obj_add_strcpy(doc, obj, "album", p->album);   else yyjson_mut_obj_add_null(doc, obj, "album");
    yyjson_mut_val *lines = yyjson_mut_arr(doc);
    for (size_t i = 0; i < p->line_count; i++) {
        const lrc_line *l = &p->lines[i];
        yyjson_mut_val *lo = yyjson_mut_obj(doc);
        if (l->has_start_ms) yyjson_mut_obj_add_uint(doc, lo, "start_ms", l->start_ms); else yyjson_mut_obj_add_null(doc, lo, "start_ms");
        if (l->has_end_ms)   yyjson_mut_obj_add_uint(doc, lo, "end_ms", l->end_ms);     else yyjson_mut_obj_add_null(doc, lo, "end_ms");
        if (l->speaker)      yyjson_mut_obj_add_strcpy(doc, lo, "speaker", l->speaker); else yyjson_mut_obj_add_null(doc, lo, "speaker");
        yyjson_mut_obj_add_bool(doc, lo, "is_background", l->is_background);
        yyjson_mut_obj_add_strcpy(doc, lo, "text", l->text ? l->text : "");
        yyjson_mut_val *words = yyjson_mut_arr(doc);
        for (size_t j = 0; j < l->word_count; j++) {
            const lrc_word *w = &l->words[j];
            yyjson_mut_val *wo = yyjson_mut_obj(doc);
            yyjson_mut_obj_add_uint(doc, wo, "start_ms", w->start_ms);
            if (w->has_end_ms) yyjson_mut_obj_add_uint(doc, wo, "end_ms", w->end_ms); else yyjson_mut_obj_add_null(doc, wo, "end_ms");
            if (w->speaker)    yyjson_mut_obj_add_strcpy(doc, wo, "speaker", w->speaker); else yyjson_mut_obj_add_null(doc, wo, "speaker");
            yyjson_mut_obj_add_bool(doc, wo, "is_background", w->is_background);
            yyjson_mut_obj_add_strcpy(doc, wo, "text", w->text ? w->text : "");
            yyjson_mut_arr_append(words, wo);
        }
        yyjson_mut_obj_add_val(doc, lo, "words", words);
        yyjson_mut_arr_append(lines, lo);
    }
    yyjson_mut_obj_add_val(doc, obj, "lines", lines);
    return obj;
}

static yyjson_mut_val *alt_to_json(yyjson_mut_doc *doc, const lrc_alt *a) {
    yyjson_mut_val *obj = yyjson_mut_obj(doc);
    yyjson_mut_obj_add_strcpy(doc, obj, "provider", a->provider ? a->provider : "");
    yyjson_mut_obj_add_strcpy(doc, obj, "source_url", a->source_url ? a->source_url : "");
    yyjson_mut_obj_add_strcpy(doc, obj, "attribution", a->attribution ? a->attribution : "");
    yyjson_mut_obj_add_strcpy(doc, obj, "license", a->license ? a->license : "");
    yyjson_mut_obj_add_strcpy(doc, obj, "sync_type", a->sync_type ? a->sync_type : "");
    yyjson_mut_obj_add_uint(doc, obj, "priority", a->priority);
    yyjson_mut_obj_add_strcpy(doc, obj, "format", a->format ? a->format : "ttml");
    yyjson_mut_obj_add_strcpy(doc, obj, "ttml", a->ttml ? a->ttml : "");
    if (a->has_lyrics) yyjson_mut_obj_add_val(doc, obj, "lyrics", parsed_to_json(doc, &a->lyrics));
    if (a->raw && a->raw[0]) yyjson_mut_obj_add_strcpy(doc, obj, "raw", a->raw);
    yyjson_mut_val *mval = NULL;
    if (a->metadata_json) {
        yyjson_doc *md = yyjson_read(a->metadata_json, strlen(a->metadata_json), 0);
        if (md) {
            mval = yyjson_val_mut_copy(doc, yyjson_doc_get_root(md));
            yyjson_doc_free(md);
        }
    }
    yyjson_mut_obj_add_val(doc, obj, "metadata", mval ? mval : yyjson_mut_obj(doc));
    return obj;
}

static yyjson_mut_val *query_to_json(yyjson_mut_doc *doc, const lrc_query *q) {
    yyjson_mut_val *o = yyjson_mut_obj(doc);
    yyjson_mut_obj_add_strcpy(doc, o, "title", q->title ? q->title : "");
    yyjson_mut_obj_add_strcpy(doc, o, "artist", q->artist ? q->artist : "");
    if (q->album)          yyjson_mut_obj_add_strcpy(doc, o, "album", q->album);           else yyjson_mut_obj_add_null(doc, o, "album");
    if (q->has_duration_ms)yyjson_mut_obj_add_uint(doc, o, "duration_ms", q->duration_ms); else yyjson_mut_obj_add_null(doc, o, "duration_ms");
    if (q->video_id)       yyjson_mut_obj_add_strcpy(doc, o, "video_id", q->video_id);     else yyjson_mut_obj_add_null(doc, o, "video_id");
    if (q->isrc)           yyjson_mut_obj_add_strcpy(doc, o, "isrc", q->isrc);             else yyjson_mut_obj_add_null(doc, o, "isrc");
    if (q->spotify_id)     yyjson_mut_obj_add_strcpy(doc, o, "spotify_id", q->spotify_id); else yyjson_mut_obj_add_null(doc, o, "spotify_id");
    if (q->apple_music_id) yyjson_mut_obj_add_strcpy(doc, o, "apple_music_id", q->apple_music_id); else yyjson_mut_obj_add_null(doc, o, "apple_music_id");
    if (q->track_url)      yyjson_mut_obj_add_strcpy(doc, o, "track_url", q->track_url);   else yyjson_mut_obj_add_null(doc, o, "track_url");
    return o;
}

static yyjson_mut_val *meta_to_json(yyjson_mut_doc *doc, const lrc_track_meta *m) {
    yyjson_mut_val *o = yyjson_mut_obj(doc);
    fw_json_mut_add_opt_str(doc, o, "title", m->title);
    fw_json_mut_add_opt_str(doc, o, "artist", m->artist);
    if (m->artist_count > 0) {
        yyjson_mut_val *a = yyjson_mut_arr(doc);
        for (size_t i = 0; i < m->artist_count; i++) yyjson_mut_arr_add_strcpy(doc, a, m->artists[i]);
        yyjson_mut_obj_add_val(doc, o, "artists", a);
    }
    fw_json_mut_add_opt_str(doc, o, "album", m->album);
    fw_json_mut_add_opt_u64(doc, o, "duration_ms", m->has_duration_ms, m->duration_ms);
    fw_json_mut_add_opt_str(doc, o, "isrc", m->isrc);
    fw_json_mut_add_opt_str(doc, o, "upc", m->upc);
    fw_json_mut_add_opt_str(doc, o, "release_date", m->release_date);
    fw_json_mut_add_opt_str(doc, o, "language", m->language);
    if (m->genre_count > 0) {
        yyjson_mut_val *a = yyjson_mut_arr(doc);
        for (size_t i = 0; i < m->genre_count; i++) yyjson_mut_arr_add_strcpy(doc, a, m->genres[i]);
        yyjson_mut_obj_add_val(doc, o, "genres", a);
    }
    if (m->songwriter_count > 0) {
        yyjson_mut_val *a = yyjson_mut_arr(doc);
        for (size_t i = 0; i < m->songwriter_count; i++) yyjson_mut_arr_add_strcpy(doc, a, m->songwriters[i]);
        yyjson_mut_obj_add_val(doc, o, "songwriters", a);
    }
    if (m->has_explicit) yyjson_mut_obj_add_bool(doc, o, "explicit", m->explicit_flag);
    if (m->has_bpm) yyjson_mut_obj_add_real(doc, o, "bpm", m->bpm);
    fw_json_mut_add_opt_str(doc, o, "musical_key", m->musical_key);
    fw_json_mut_add_opt_u64(doc, o, "track_number", m->has_track_number, m->track_number);
    fw_json_mut_add_opt_u64(doc, o, "disc_number", m->has_disc_number, m->disc_number);
    fw_json_mut_add_opt_str(doc, o, "artwork_url", m->artwork_url);
    fw_json_mut_add_opt_str(doc, o, "preview_url", m->preview_url);
    fw_json_mut_add_opt_str(doc, o, "copyright", m->copyright);
    if (m->id_count > 0) {
        yyjson_mut_val *ids = yyjson_mut_obj(doc);
        for (size_t i = 0; i < m->id_count; i++) yyjson_mut_obj_add_strcpy(doc, ids, m->ids[i].key, m->ids[i].val);
        yyjson_mut_obj_add_val(doc, o, "ids", ids);
    }
    if (m->link_count > 0) {
        yyjson_mut_val *links = yyjson_mut_obj(doc);
        for (size_t i = 0; i < m->link_count; i++) yyjson_mut_obj_add_strcpy(doc, links, m->links[i].key, m->links[i].val);
        yyjson_mut_obj_add_val(doc, o, "links", links);
    }
    return o;
}

fw_status lrc_query_from_json(const char *json, size_t len, lrc_query *out) {
    if (!json || !out) return FW_ERR_INVALID;
    memset(out, 0, sizeof(*out));
    yyjson_doc *d = yyjson_read(json, len, 0);
    if (!d) return FW_ERR_PARSE;
    yyjson_val *r = yyjson_doc_get_root(d);
    if (!yyjson_is_obj(r)) { yyjson_doc_free(d); return FW_ERR_PARSE; }
    const char *s;
    if ((s = fw_json_str(r, "title")) != NULL) out->title = fw_strdup(s);
    if ((s = fw_json_str(r, "artist")) != NULL) out->artist = fw_strdup(s);
    if ((s = fw_json_str(r, "album")) != NULL) out->album = fw_strdup(s);
    if (fw_json_u64(r, "duration_ms", &out->duration_ms)) out->has_duration_ms = true;
    if ((s = fw_json_str(r, "video_id")) != NULL) out->video_id = fw_strdup(s);
    if ((s = fw_json_str(r, "isrc")) != NULL) out->isrc = fw_strdup(s);
    if ((s = fw_json_str(r, "spotify_id")) != NULL) out->spotify_id = fw_strdup(s);
    if ((s = fw_json_str(r, "apple_music_id")) != NULL) out->apple_music_id = fw_strdup(s);
    if ((s = fw_json_str(r, "track_url")) != NULL) out->track_url = fw_strdup(s);
    bool full = false;
    if (fw_json_bool(r, "full", &full)) out->full = full;
    yyjson_doc_free(d);
    return FW_OK;
}

char *lrc_alt_list_to_json(const lrc_alt_list *list, bool pretty) {
    if (!list) return fw_strdup("[]");
    yyjson_mut_doc *doc = yyjson_mut_doc_new(NULL);
    yyjson_mut_val *arr = yyjson_mut_arr(doc);
    yyjson_mut_doc_set_root(doc, arr);
    for (size_t i = 0; i < list->count; i++) yyjson_mut_arr_append(arr, alt_to_json(doc, &list->items[i]));
    char *s = yyjson_mut_write(doc, pretty ? YYJSON_WRITE_PRETTY : 0, NULL);
    yyjson_mut_doc_free(doc);
    return s;
}

char *lrc_response_to_json(const lrc_response *r, bool pretty) {
    if (!r) return NULL;
    yyjson_mut_doc *doc = yyjson_mut_doc_new(NULL);
    yyjson_mut_val *root = yyjson_mut_obj(doc);
    yyjson_mut_doc_set_root(doc, root);
    yyjson_mut_obj_add_val(doc, root, "query", query_to_json(doc, &r->query));
    yyjson_mut_obj_add_val(doc, root, "meta", meta_to_json(doc, &r->meta));

    yyjson_mut_val *po = yyjson_mut_arr(doc);
    for (size_t i = 0; i < r->priority_count; i++) {
        yyjson_mut_val *e = yyjson_mut_obj(doc);
        yyjson_mut_obj_add_strcpy(doc, e, "provider", r->priority_order[i].provider);
        yyjson_mut_obj_add_strcpy(doc, e, "sync_type", r->priority_order[i].sync_type);
        yyjson_mut_obj_add_uint(doc, e, "priority", r->priority_order[i].priority);
        yyjson_mut_arr_append(po, e);
    }
    yyjson_mut_obj_add_val(doc, root, "priority_order", po);

    yyjson_mut_val *provs = yyjson_mut_obj(doc);
    for (size_t g = 0; g < r->provider_count; g++) {
        yyjson_mut_val *arr = yyjson_mut_arr(doc);
        for (size_t j = 0; j < r->providers[g].count; j++) {
            yyjson_mut_arr_append(arr, alt_to_json(doc, &r->providers[g].items[j]));
        }
        yyjson_mut_obj_add_val(doc, provs, r->providers[g].provider, arr);
    }
    yyjson_mut_obj_add_val(doc, root, "providers", provs);

    yyjson_mut_val *errs = yyjson_mut_arr(doc);
    for (size_t i = 0; i < r->error_count; i++) {
        yyjson_mut_val *e = yyjson_mut_obj(doc);
        yyjson_mut_obj_add_strcpy(doc, e, "provider", r->errors[i].provider);
        yyjson_mut_obj_add_strcpy(doc, e, "message", r->errors[i].message);
        yyjson_mut_arr_append(errs, e);
    }
    yyjson_mut_obj_add_val(doc, root, "errors", errs);

    char *s = yyjson_mut_write(doc, pretty ? YYJSON_WRITE_PRETTY : 0, NULL);
    yyjson_mut_doc_free(doc);
    return s;
}
