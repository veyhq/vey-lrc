#include "lrc_validate.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "unicode_tables.inc"

const char *lrc_grade_str(lrc_validation_grade g) {
    switch (g) {
        case LRC_GRADE_EXCELLENT:       return "excellent";
        case LRC_GRADE_HIGH_CONFIDENCE: return "high-confidence";
        case LRC_GRADE_ACCEPTABLE:      return "acceptable";
        default:                        return "reject";
    }
}

bool lrc_unicode_is_alnum(uint32_t cp) {
    if (cp < 0x80u) {
        return (cp >= '0' && cp <= '9') || (cp >= 'A' && cp <= 'Z') || (cp >= 'a' && cp <= 'z');
    }
    size_t lo = 0, hi = ALNUM_RANGE_COUNT;
    while (lo < hi) {
        size_t mid = lo + (hi - lo) / 2;
        if (cp < ALNUM_RANGES[mid].lo) hi = mid;
        else if (cp > ALNUM_RANGES[mid].hi) lo = mid + 1;
        else return true;
    }
    return false;
}

size_t lrc_unicode_to_lower(uint32_t cp, uint32_t out[3]) {
    if (cp < 0x80u) {
        out[0] = (cp >= 'A' && cp <= 'Z') ? (cp + 32u) : cp;
        return 1;
    }
    for (size_t i = 0; i < LOWER3_COUNT; i++) {
        if (LOWER3_TBL[i].from == cp) {
            for (size_t k = 0; k < LOWER3_TBL[i].len; k++) out[k] = LOWER3_TBL[i].to[k];
            return LOWER3_TBL[i].len;
        }
    }
    size_t lo = 0, hi = LOWER1_COUNT;
    while (lo < hi) {
        size_t mid = lo + (hi - lo) / 2;
        if (cp < LOWER1_TBL[mid].from) hi = mid;
        else if (cp > LOWER1_TBL[mid].from) lo = mid + 1;
        else { out[0] = LOWER1_TBL[mid].to; return 1; }
    }
    out[0] = cp;
    return 1;
}

uint32_t lrc_fold_latin_diacritic(uint32_t ch) {
    switch (ch) {
        case 0xE0: case 0xE1: case 0xE2: case 0xE3: case 0xE4: case 0xE5:
        case 0x101: case 0x103: case 0x105: return 'a';
        case 0xE7: case 0x107: case 0x109: case 0x10B: case 0x10D: return 'c';
        case 0x10F: case 0x111: return 'd';
        case 0xE8: case 0xE9: case 0xEA: case 0xEB: case 0x113: case 0x115:
        case 0x117: case 0x119: case 0x11B: return 'e';
        case 0x11D: case 0x11F: case 0x121: case 0x123: return 'g';
        case 0x125: case 0x127: return 'h';
        case 0xEC: case 0xED: case 0xEE: case 0xEF: case 0x129: case 0x12B:
        case 0x12D: case 0x12F: case 0x131: return 'i';
        case 0x135: return 'j';
        case 0x137: return 'k';
        case 0x13A: case 0x13C: case 0x13E: case 0x140: case 0x142: return 'l';
        case 0xF1: case 0x144: case 0x146: case 0x148: return 'n';
        case 0xF2: case 0xF3: case 0xF4: case 0xF5: case 0xF6: case 0xF8:
        case 0x14D: case 0x14F: case 0x151: return 'o';
        case 0x155: case 0x157: case 0x159: return 'r';
        case 0x15B: case 0x15D: case 0x15F: case 0x161: return 's';
        case 0x163: case 0x165: case 0x167: return 't';
        case 0xF9: case 0xFA: case 0xFB: case 0xFC: case 0x169: case 0x16B:
        case 0x16D: case 0x16F: case 0x171: case 0x173: return 'u';
        case 0x175: return 'w';
        case 0xFD: case 0xFF: case 0x177: return 'y';
        case 0x17A: case 0x17C: case 0x17E: return 'z';
        default: return ch;
    }
}

/* --------------------------------------------------------------- NFKC subset & compose */
static bool is_combining_mark(uint32_t c) {
    return (c >= 0x0300u && c <= 0x036Fu) ||
           (c >= 0x1AB0u && c <= 0x1AFFu) ||
           (c >= 0x1DC0u && c <= 0x1DFFu) ||
           (c >= 0x20D0u && c <= 0x20FFu) ||
           (c >= 0xFE20u && c <= 0xFEFFu);
}

static bool is_apostrophe_like(uint32_t c) {
    return c == '\'' || c == 0x2018u || c == 0x2019u || c == 0x02BCu || c == '`' || c == 0xFF07u;
}

static uint32_t ascii_upper(uint32_t c) {
    return (c >= 'a' && c <= 'z') ? (c - 32u) : c;
}
static bool is_ascii_alpha(uint32_t c) {
    return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z');
}
static bool is_ascii_lower(uint32_t c) {
    return (c >= 'a' && c <= 'z');
}

static uint32_t latin1_composed(uint32_t base, uint32_t mark) {
    uint32_t up = ascii_upper(base);
    uint32_t cp = 0;
    if      (up == 'A' && mark == 0x0300u) cp = 0x00C0u;
    else if (up == 'A' && mark == 0x0301u) cp = 0x00C1u;
    else if (up == 'A' && mark == 0x0302u) cp = 0x00C2u;
    else if (up == 'A' && mark == 0x0303u) cp = 0x00C3u;
    else if (up == 'A' && mark == 0x0308u) cp = 0x00C4u;
    else if (up == 'A' && mark == 0x030Au) cp = 0x00C5u;
    else if (up == 'E' && mark == 0x0300u) cp = 0x00C8u;
    else if (up == 'E' && mark == 0x0301u) cp = 0x00C9u;
    else if (up == 'E' && mark == 0x0302u) cp = 0x00CAu;
    else if (up == 'E' && mark == 0x0308u) cp = 0x00CBu;
    else if (up == 'I' && mark == 0x0300u) cp = 0x00CCu;
    else if (up == 'I' && mark == 0x0301u) cp = 0x00CDu;
    else if (up == 'I' && mark == 0x0302u) cp = 0x00CEu;
    else if (up == 'I' && mark == 0x0308u) cp = 0x00CFu;
    else if (up == 'N' && mark == 0x0303u) cp = 0x00D1u;
    else if (up == 'O' && mark == 0x0300u) cp = 0x00D2u;
    else if (up == 'O' && mark == 0x0301u) cp = 0x00D3u;
    else if (up == 'O' && mark == 0x0302u) cp = 0x00D4u;
    else if (up == 'O' && mark == 0x0303u) cp = 0x00D5u;
    else if (up == 'O' && mark == 0x0308u) cp = 0x00D6u;
    else if (up == 'U' && mark == 0x0300u) cp = 0x00D9u;
    else if (up == 'U' && mark == 0x0301u) cp = 0x00DAu;
    else if (up == 'U' && mark == 0x0302u) cp = 0x00DBu;
    else if (up == 'U' && mark == 0x0308u) cp = 0x00DCu;
    else if (up == 'Y' && mark == 0x0301u) cp = 0x00DDu;
    else if (up == 'Y' && mark == 0x0308u) return (base == 'Y') ? 0x0178u : 0x00FFu;
    else return 0;
    if (is_ascii_lower(base) && cp >= 0x00C0u && cp <= 0x00DDu) return cp + 0x20u;
    return cp;
}

static uint32_t compose_pair(uint32_t base, uint32_t mark) {
    uint32_t l1 = latin1_composed(base, mark);
    if (l1) return l1;

    static const struct { uint32_t b, m, cp; } EXT_A[] = {
        {'A',0x0304,0x0100},{'A',0x0306,0x0102},{'A',0x0328,0x0104},
        {'C',0x0301,0x0106},{'C',0x0302,0x0108},{'C',0x0307,0x010A},{'C',0x030C,0x010C},
        {'D',0x030C,0x010E},
        {'E',0x0304,0x0112},{'E',0x0306,0x0114},{'E',0x0307,0x0116},{'E',0x0328,0x0118},{'E',0x030C,0x011A},
        {'G',0x0302,0x011C},{'G',0x0306,0x011E},{'G',0x0307,0x0120},{'G',0x0327,0x0122},
        {'H',0x0302,0x0124},
        {'I',0x0303,0x0128},{'I',0x0304,0x012A},{'I',0x0306,0x012C},{'I',0x0328,0x012E},
        {'J',0x0302,0x0134},{'K',0x0327,0x0136},
        {'L',0x0301,0x0139},{'L',0x0327,0x013B},{'L',0x030C,0x013D},
        {'N',0x0301,0x0143},{'N',0x0327,0x0145},{'N',0x030C,0x0147},
        {'O',0x0304,0x014C},{'O',0x0306,0x014E},{'O',0x030B,0x0150},
        {'R',0x0301,0x0154},{'R',0x030C,0x0158},
        {'S',0x0301,0x015A},{'S',0x0302,0x015C},{'S',0x0327,0x015E},{'S',0x030C,0x0160},
        {'T',0x0327,0x0162},{'T',0x030C,0x0164},
        {'U',0x0303,0x0168},{'U',0x0304,0x016A},{'U',0x0306,0x016C},{'U',0x030A,0x016E},{'U',0x030B,0x0170},{'U',0x0328,0x0172},
        {'Y',0x0302,0x0176},
        {'Z',0x0301,0x0179},{'Z',0x0307,0x017B},{'Z',0x030C,0x017D},
        {'O',0x031B,0x01A0},{'U',0x031B,0x01AF}
    };
    if (is_ascii_alpha(base)) {
        uint32_t up = ascii_upper(base);
        for (size_t i = 0; i < sizeof(EXT_A) / sizeof(EXT_A[0]); i++) {
            if (EXT_A[i].b == up && EXT_A[i].m == mark) {
                return is_ascii_lower(base) ? (EXT_A[i].cp + 1u) : EXT_A[i].cp;
            }
        }
    }
    if (base == 'I' && mark == 0x0307u) return 0x0130u;
    switch (base) {
        case 0x0391u: if (mark == 0x0301u) return 0x0386u; break;
        case 0x0395u: if (mark == 0x0301u) return 0x0388u; break;
        case 0x0397u: if (mark == 0x0301u) return 0x0389u; break;
        case 0x0399u: if (mark == 0x0301u) return 0x038Au; if (mark == 0x0308u) return 0x03AAu; break;
        case 0x039Fu: if (mark == 0x0301u) return 0x038Cu; break;
        case 0x03A5u: if (mark == 0x0301u) return 0x038Eu; if (mark == 0x0308u) return 0x03ABu; break;
        case 0x03A9u: if (mark == 0x0301u) return 0x038Fu; break;
        case 0x03B1u: if (mark == 0x0301u) return 0x03ACu; break;
        case 0x03B5u: if (mark == 0x0301u) return 0x03ADu; break;
        case 0x03B7u: if (mark == 0x0301u) return 0x03AEu; break;
        case 0x03B9u: if (mark == 0x0301u) return 0x03AFu; if (mark == 0x0308u) return 0x03CAu; break;
        case 0x03BFu: if (mark == 0x0301u) return 0x03CCu; break;
        case 0x03C5u: if (mark == 0x0301u) return 0x03CDu; if (mark == 0x0308u) return 0x03CBu; break;
        case 0x03C9u: if (mark == 0x0301u) return 0x03CEu; break;
        case 0x03CAu: if (mark == 0x0301u) return 0x0390u; break;
        case 0x03CBu: if (mark == 0x0301u) return 0x03B0u; break;
        case 0x0415u: if (mark == 0x0308u) return 0x0401u; break;
        case 0x0435u: if (mark == 0x0308u) return 0x0451u; break;
        case 0x0418u: if (mark == 0x0306u) return 0x0419u; if (mark == 0x0301u) return 0x0406u; break;
        case 0x0438u: if (mark == 0x0306u) return 0x0439u; if (mark == 0x0301u) return 0x0456u; break;
        case 0x0406u: if (mark == 0x0308u) return 0x0407u; break;
        case 0x0456u: if (mark == 0x0308u) return 0x0457u; break;
        case 0x0413u: if (mark == 0x0306u) return 0x0402u; break;
        case 0x0433u: if (mark == 0x0306u) return 0x0491u; break;
        default: break;
    }
    return 0;
}

typedef struct cp_vec {
    uint32_t *data;
    size_t    len;
    size_t    cap;
} cp_vec;

static bool cp_push(cp_vec *v, uint32_t c) {
    if (v->len == v->cap) {
        size_t nc = v->cap ? v->cap * 2 : 64;
        uint32_t *nd = (uint32_t *)realloc(v->data, nc * sizeof(uint32_t));
        if (!nd) return false;
        v->data = nd;
        v->cap = nc;
    }
    v->data[v->len++] = c;
    return true;
}

static void cp_push_str(cp_vec *v, const char *s) {
    while (*s) cp_push(v, (unsigned char)*s++);
}

static void push_compatibility(cp_vec *out, uint32_t c) {
    if (c == 0x00A0u || (c >= 0x2000u && c <= 0x200Au) || c == 0x202Fu || c == 0x205Fu || c == 0x3000u) {
        cp_push(out, ' ');
    } else if ((c >= 0x200Bu && c <= 0x200Du) || c == 0x2060u || c == 0xFEFFu || c == 0x00ADu) {
        /* drop zero-width */
    } else if (c >= 0xFF01u && c <= 0xFF5Eu) {
        cp_push(out, c - 0xFEE0u);
    } else if (c == 0xFB00u) cp_push_str(out, "ff");
    else if (c == 0xFB01u) cp_push_str(out, "fi");
    else if (c == 0xFB02u) cp_push_str(out, "fl");
    else if (c == 0xFB03u) cp_push_str(out, "ffi");
    else if (c == 0xFB04u) cp_push_str(out, "ffl");
    else if (c == 0xFB05u || c == 0xFB06u) cp_push_str(out, "st");
    else if (c == 0x00B5u) cp_push(out, 0x03BCu);
    else if (c == 0x017Fu) cp_push(out, 's');
    else if (c == 0x00B2u) cp_push(out, '2');
    else if (c == 0x00B3u) cp_push(out, '3');
    else if (c == 0x00B9u) cp_push(out, '1');
    else if (c == 0x2070u) cp_push(out, '0');
    else if (c >= 0x2074u && c <= 0x2079u) cp_push(out, '0' + (c - 0x2070u));
    else if (c >= 0x2080u && c <= 0x2089u) cp_push(out, '0' + (c - 0x2080u));
    else if (c >= 0x2460u && c <= 0x2473u) {
        char buf[8];
        snprintf(buf, sizeof(buf), "%u", (unsigned)(c - 0x2460u + 1u));
        cp_push_str(out, buf);
    }
    else if (c == 0x00BCu) cp_push_str(out, "1/4");
    else if (c == 0x00BDu) cp_push_str(out, "1/2");
    else if (c == 0x00BEu) cp_push_str(out, "3/4");
    else if (c == 0x2153u) cp_push_str(out, "1/3");
    else if (c == 0x2154u) cp_push_str(out, "2/3");
    else if (c == 0x215Bu) cp_push_str(out, "1/8");
    else if (c == 0x215Cu) cp_push_str(out, "3/8");
    else if (c == 0x215Du) cp_push_str(out, "5/8");
    else if (c == 0x215Eu) cp_push_str(out, "7/8");
    else cp_push(out, c);
}

static void push_utf8_cp(fw_buf *b, uint32_t cp) {
    char u[4];
    size_t n = fw_utf8_encode(cp, u);
    fw_buf_append(b, u, n);
}

bool lrc_tokenize_words(const char *text, size_t len, char ***out_tokens, size_t *out_count) {
    if (!out_tokens || !out_count) return false;
    *out_tokens = NULL;
    *out_count = 0;
    if (!text || len == 0) return true;

    cp_vec expanded = {0}, composed = {0}, lowered = {0};
    size_t pos = 0;
    while (pos < len) {
        uint32_t cp = 0;
        size_t adv = fw_utf8_decode(text + pos, len - pos, &cp);
        if (adv == 0) break;
        push_compatibility(&expanded, cp);
        pos += adv;
    }

    for (size_t i = 0; i < expanded.len; i++) {
        uint32_t c = expanded.data[i];
        if (is_combining_mark(c) && composed.len > 0) {
            uint32_t comp = compose_pair(composed.data[composed.len - 1], c);
            if (comp != 0) {
                composed.data[composed.len - 1] = comp;
                continue;
            }
        }
        cp_push(&composed, c);
    }
    free(expanded.data);

    for (size_t i = 0; i < composed.len; i++) {
        uint32_t out_cp[3];
        size_t n = lrc_unicode_to_lower(composed.data[i], out_cp);
        for (size_t k = 0; k < n; k++) cp_push(&lowered, out_cp[k]);
    }
    free(composed.data);

    char **tokens = NULL;
    size_t tcount = 0;
    fw_buf cur;
    fw_buf_init(&cur);

    for (size_t i = 0; i < lowered.len; i++) {
        uint32_t c = lowered.data[i];
        if (is_apostrophe_like(c) && cur.len > 0 && i + 1 < lowered.len && lrc_unicode_is_alnum(lowered.data[i + 1])) {
            continue;
        }
        if (c == 0x00DFu) {
            fw_buf_puts(&cur, "ss");
        } else if (c == 0x03C2u) {
            push_utf8_cp(&cur, 0x03C3u);
        } else if (lrc_unicode_is_alnum(c)) {
            push_utf8_cp(&cur, c);
        } else if (is_combining_mark(c)) {
            if (cur.len > 0) push_utf8_cp(&cur, c);
        } else {
            if (cur.len > 0) {
                char **nt = (char **)realloc(tokens, (tcount + 1) * sizeof(char *));
                if (!nt) {
                    fw_buf_free(&cur);
                    lrc_free_tokens(tokens, tcount);
                    free(lowered.data);
                    return false;
                }
                tokens = nt;
                tokens[tcount++] = fw_buf_take(&cur, NULL);
            }
        }
    }
    if (cur.len > 0) {
        char **nt = (char **)realloc(tokens, (tcount + 1) * sizeof(char *));
        if (!nt) {
            fw_buf_free(&cur);
            lrc_free_tokens(tokens, tcount);
            free(lowered.data);
            return false;
        }
        tokens = nt;
        tokens[tcount++] = fw_buf_take(&cur, NULL);
    } else {
        fw_buf_free(&cur);
    }
    free(lowered.data);

    *out_tokens = tokens;
    *out_count = tcount;
    return true;
}

void lrc_free_tokens(char **tokens, size_t count) {
    if (!tokens) return;
    for (size_t i = 0; i < count; i++) free(tokens[i]);
    free(tokens);
}

static char *join_tokens(char **tokens, size_t count) {
    fw_buf b;
    fw_buf_init(&b);
    for (size_t i = 0; i < count; i++) {
        if (i > 0) fw_buf_putc(&b, ' ');
        fw_buf_puts(&b, tokens[i]);
    }
    return fw_buf_take(&b, NULL);
}

char *lrc_normalize_lyrics_text(const char *text, size_t len) {
    char **tokens = NULL;
    size_t n = 0;
    if (!lrc_tokenize_words(text, len, &tokens, &n)) return NULL;
    char *s = join_tokens(tokens, n);
    lrc_free_tokens(tokens, n);
    return s;
}

/* --------------------------------------------------------------- LCS Alignment */
typedef struct raw_step {
    uint8_t kind; /* 0=match, 1=missing, 2=extra */
    size_t  ri, ci;
} raw_step;

static void compute_percentages(size_t matched, size_t rcount, size_t ccount, double *out_acc, double *out_sim) {
    if (rcount == 0 && ccount == 0) { *out_acc = 100.0; *out_sim = 100.0; return; }
    if (rcount == 0) { *out_acc = 0.0; *out_sim = 0.0; return; }
    *out_acc = (double)matched * 100.0 / (double)rcount;
    *out_sim = 2.0 * (double)matched * 100.0 / (double)(rcount + ccount);
}

static bool push_op(lrc_word_alignment *a, lrc_align_op op) {
    lrc_align_op *na = (lrc_align_op *)realloc(a->operations, (a->operation_count + 1) * sizeof(lrc_align_op));
    if (!na) return false;
    a->operations = na;
    na[a->operation_count++] = op;
    return true;
}

static void flush_gap(
    char **ref_tok, size_t *gmiss, size_t *gmiss_n,
    char **cand_tok, size_t *gext, size_t *gext_n,
    lrc_word_alignment *a
) {
    size_t pairs = (*gmiss_n < *gext_n) ? *gmiss_n : *gext_n;
    for (size_t k = 0; k < pairs; k++) {
        const char *rw = ref_tok[gmiss[k]];
        const char *cw = cand_tok[gext[k]];
        lrc_align_op op = { LRC_OP_SUBSTITUTE, NULL, fw_strdup(rw), fw_strdup(cw) };
        push_op(a, op);
        lrc_substituted_word *ns = (lrc_substituted_word *)realloc(
            a->substituted_words, (a->substituted_count + 1) * sizeof(*ns));
        if (ns) {
            a->substituted_words = ns;
            ns[a->substituted_count].reference_word = fw_strdup(rw);
            ns[a->substituted_count].candidate_word = fw_strdup(cw);
            a->substituted_count++;
        }
    }
    for (size_t k = pairs; k < *gmiss_n; k++) {
        const char *rw = ref_tok[gmiss[k]];
        lrc_align_op op = { LRC_OP_MISSING, fw_strdup(rw), NULL, NULL };
        push_op(a, op);
        char **nm = (char **)realloc(a->missing_words, (a->missing_count + 1) * sizeof(char *));
        if (nm) { a->missing_words = nm; nm[a->missing_count++] = fw_strdup(rw); }
    }
    for (size_t k = pairs; k < *gext_n; k++) {
        const char *cw = cand_tok[gext[k]];
        lrc_align_op op = { LRC_OP_EXTRA, fw_strdup(cw), NULL, NULL };
        push_op(a, op);
        char **ne = (char **)realloc(a->extra_words, (a->extra_count + 1) * sizeof(char *));
        if (ne) { a->extra_words = ne; ne[a->extra_count++] = fw_strdup(cw); }
    }
    *gmiss_n = 0;
    *gext_n = 0;
}

static fw_status align_token_arrays(char **ref_tok, size_t n, char **cand_tok, size_t m, lrc_word_alignment *out) {
    memset(out, 0, sizeof(*out));
    out->reference_word_count = n;
    out->candidate_word_count = m;

    size_t width = m + 1;
    uint32_t *dp = (uint32_t *)calloc((n + 1) * width, sizeof(uint32_t));
    if (!dp) return FW_ERR_OOM;

    for (size_t i = 1; i <= n; i++) {
        for (size_t j = 1; j <= m; j++) {
            if (strcmp(ref_tok[i - 1], cand_tok[j - 1]) == 0) {
                dp[i * width + j] = dp[(i - 1) * width + (j - 1)] + 1u;
            } else {
                uint32_t up = dp[(i - 1) * width + j];
                uint32_t left = dp[i * width + (j - 1)];
                dp[i * width + j] = (up > left) ? up : left;
            }
        }
    }

    raw_step *rev = (raw_step *)malloc((n + m + 1) * sizeof(raw_step));
    if (!rev) { free(dp); return FW_ERR_OOM; }
    size_t rlen = 0;
    size_t i = n, j = m;
    while (i > 0 || j > 0) {
        if (i > 0 && j > 0 && strcmp(ref_tok[i - 1], cand_tok[j - 1]) == 0) {
            rev[rlen++] = (raw_step){ 0, i - 1, j - 1 };
            i--; j--;
        } else if (j > 0 && (i == 0 || dp[i * width + (j - 1)] > dp[(i - 1) * width + j])) {
            rev[rlen++] = (raw_step){ 2, 0, j - 1 };
            j--;
        } else {
            rev[rlen++] = (raw_step){ 1, i - 1, 0 };
            i--;
        }
    }
    free(dp);

    size_t *gmiss = (size_t *)malloc((n + 1) * sizeof(size_t));
    size_t *gext  = (size_t *)malloc((m + 1) * sizeof(size_t));
    size_t gmiss_n = 0, gext_n = 0;
    if (!gmiss || !gext) {
        free(rev); free(gmiss); free(gext);
        return FW_ERR_OOM;
    }

    for (size_t k = rlen; k > 0; k--) {
        raw_step st = rev[k - 1];
        if (st.kind == 0) {
            flush_gap(ref_tok, gmiss, &gmiss_n, cand_tok, gext, &gext_n, out);
            out->matched_count++;
            lrc_align_op op = { LRC_OP_MATCH, fw_strdup(ref_tok[st.ri]), NULL, NULL };
            push_op(out, op);
        } else if (st.kind == 1) {
            gmiss[gmiss_n++] = st.ri;
        } else {
            gext[gext_n++] = st.ci;
        }
    }
    flush_gap(ref_tok, gmiss, &gmiss_n, cand_tok, gext, &gext_n, out);

    free(rev);
    free(gmiss);
    free(gext);
    compute_percentages(out->matched_count, n, m, &out->word_accuracy, &out->sequence_similarity);
    return FW_OK;
}

fw_status lrc_align_words(const char *ref_text, size_t ref_len, const char *cand_text, size_t cand_len, lrc_word_alignment *out) {
    if (!out) return FW_ERR_INVALID;
    char **rt = NULL, **ct = NULL;
    size_t rn = 0, cn = 0;
    if (!lrc_tokenize_words(ref_text, ref_len, &rt, &rn) ||
        !lrc_tokenize_words(cand_text, cand_len, &ct, &cn)) {
        lrc_free_tokens(rt, rn);
        lrc_free_tokens(ct, cn);
        return FW_ERR_OOM;
    }
    fw_status st = align_token_arrays(rt, rn, ct, cn, out);
    lrc_free_tokens(rt, rn);
    lrc_free_tokens(ct, cn);
    return st;
}

void lrc_word_alignment_free(lrc_word_alignment *a) {
    if (!a) return;
    for (size_t i = 0; i < a->operation_count; i++) {
        free(a->operations[i].word);
        free(a->operations[i].reference_word);
        free(a->operations[i].candidate_word);
    }
    free(a->operations);
    lrc_free_tokens(a->missing_words, a->missing_count);
    lrc_free_tokens(a->extra_words, a->extra_count);
    for (size_t i = 0; i < a->substituted_count; i++) {
        free(a->substituted_words[i].reference_word);
        free(a->substituted_words[i].candidate_word);
    }
    free(a->substituted_words);
    memset(a, 0, sizeof(*a));
}

fw_status lrc_validate_lyrics_candidate(const char *ref_text, size_t ref_len, const char *cand_text, size_t cand_len, lrc_validation_result *out) {
    if (!out) return FW_ERR_INVALID;
    memset(out, 0, sizeof(*out));
    char **rt = NULL, **ct = NULL;
    size_t rn = 0, cn = 0;
    if (!lrc_tokenize_words(ref_text, ref_len, &rt, &rn) ||
        !lrc_tokenize_words(cand_text, cand_len, &ct, &cn)) {
        lrc_free_tokens(rt, rn);
        lrc_free_tokens(ct, cn);
        return FW_ERR_OOM;
    }
    lrc_word_alignment al;
    fw_status st = align_token_arrays(rt, rn, ct, cn, &al);
    if (st != FW_OK) {
        lrc_free_tokens(rt, rn);
        lrc_free_tokens(ct, cn);
        return st;
    }

    out->normalized_reference = join_tokens(rt, rn);
    out->normalized_candidate = join_tokens(ct, cn);
    lrc_free_tokens(rt, rn);
    lrc_free_tokens(ct, cn);

    out->word_accuracy = al.word_accuracy;
    out->sequence_similarity = al.sequence_similarity;
    out->accepted = (al.word_accuracy >= LRC_MIN_WORD_ACCURACY_PERCENT &&
                     al.sequence_similarity >= LRC_MIN_SEQUENCE_SIMILARITY_PERCENT);
    if (!out->accepted) {
        out->grade = LRC_GRADE_REJECT;
    } else {
        double weaker = (al.word_accuracy < al.sequence_similarity) ? al.word_accuracy : al.sequence_similarity;
        if (weaker >= LRC_EXCELLENT_MIN_PERCENT) out->grade = LRC_GRADE_EXCELLENT;
        else if (weaker >= LRC_HIGH_CONFIDENCE_MIN_PERCENT) out->grade = LRC_GRADE_HIGH_CONFIDENCE;
        else out->grade = LRC_GRADE_ACCEPTABLE;
    }

    /* Transfer missing/extra/substituted ownership */
    out->missing_words = al.missing_words; al.missing_words = NULL;
    out->missing_count = al.missing_count; al.missing_count = 0;
    out->extra_words   = al.extra_words;   al.extra_words = NULL;
    out->extra_count   = al.extra_count;   al.extra_count = 0;
    out->substituted_words = al.substituted_words; al.substituted_words = NULL;
    out->substituted_count = al.substituted_count; al.substituted_count = 0;
    lrc_word_alignment_free(&al);
    return FW_OK;
}

void lrc_validation_result_free(lrc_validation_result *v) {
    if (!v) return;
    free(v->normalized_reference);
    free(v->normalized_candidate);
    lrc_free_tokens(v->missing_words, v->missing_count);
    lrc_free_tokens(v->extra_words, v->extra_count);
    for (size_t i = 0; i < v->substituted_count; i++) {
        free(v->substituted_words[i].reference_word);
        free(v->substituted_words[i].candidate_word);
    }
    free(v->substituted_words);
    memset(v, 0, sizeof(*v));
}
