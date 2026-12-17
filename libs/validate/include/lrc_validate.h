#ifndef LRC_VALIDATE_H
#define LRC_VALIDATE_H

#include "vey_fw.h"

#ifdef __cplusplus
extern "C" {
#endif

#define LRC_MIN_WORD_ACCURACY_PERCENT       80.0
#define LRC_MIN_SEQUENCE_SIMILARITY_PERCENT 80.0
#define LRC_EXCELLENT_MIN_PERCENT           95.0
#define LRC_HIGH_CONFIDENCE_MIN_PERCENT     90.0

typedef enum lrc_validation_grade {
    LRC_GRADE_EXCELLENT = 0,
    LRC_GRADE_HIGH_CONFIDENCE = 1,
    LRC_GRADE_ACCEPTABLE = 2,
    LRC_GRADE_REJECT = 3
} lrc_validation_grade;

const char *lrc_grade_str(lrc_validation_grade g);

typedef enum lrc_align_op_kind {
    LRC_OP_MATCH = 0,
    LRC_OP_SUBSTITUTE = 1,
    LRC_OP_MISSING = 2,
    LRC_OP_EXTRA = 3
} lrc_align_op_kind;

typedef struct lrc_align_op {
    lrc_align_op_kind kind;
    char *word;           /* match / missing / extra */
    char *reference_word; /* substitute */
    char *candidate_word; /* substitute */
} lrc_align_op;

typedef struct lrc_substituted_word {
    char *reference_word;
    char *candidate_word;
} lrc_substituted_word;

typedef struct lrc_word_alignment {
    lrc_align_op         *operations;
    size_t                operation_count;
    size_t                matched_count;
    char                **missing_words;
    size_t                missing_count;
    char                **extra_words;
    size_t                extra_count;
    lrc_substituted_word *substituted_words;
    size_t                substituted_count;
    size_t                reference_word_count;
    size_t                candidate_word_count;
    double                word_accuracy;
    double                sequence_similarity;
} lrc_word_alignment;

typedef struct lrc_validation_result {
    char                 *normalized_reference;
    char                 *normalized_candidate;
    double                word_accuracy;
    double                sequence_similarity;
    char                **missing_words;
    size_t                missing_count;
    char                **extra_words;
    size_t                extra_count;
    lrc_substituted_word *substituted_words;
    size_t                substituted_count;
    bool                  accepted;
    lrc_validation_grade  grade;
} lrc_validation_result;

char *lrc_normalize_lyrics_text(const char *text, size_t len);
bool  lrc_tokenize_words(const char *text, size_t len, char ***out_tokens, size_t *out_count);
void  lrc_free_tokens(char **tokens, size_t count);

fw_status lrc_align_words(const char *ref_text, size_t ref_len, const char *cand_text, size_t cand_len, lrc_word_alignment *out);
void      lrc_word_alignment_free(lrc_word_alignment *a);

fw_status lrc_validate_lyrics_candidate(const char *ref_text, size_t ref_len, const char *cand_text, size_t cand_len, lrc_validation_result *out);
void      lrc_validation_result_free(lrc_validation_result *v);

/* Unicode helpers shared with core/providers */
bool     lrc_unicode_is_alnum(uint32_t cp);
size_t   lrc_unicode_to_lower(uint32_t cp, uint32_t out[3]);
uint32_t lrc_fold_latin_diacritic(uint32_t cp);

#ifdef __cplusplus
}
#endif

#endif /* LRC_VALIDATE_H */
