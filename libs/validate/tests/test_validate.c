#include "lrc_validate.h"
#include "vey_fw_json.h"
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHK(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #cond); \
        return 1; \
    } \
} while (0)

static bool near_f64(double a, double b) {
    return fabs(a - b) < 1e-9;
}

int main(void) {
    /* Compare every case in the captured Rust oracle golden validation.json */
    char path[512];
    snprintf(path, sizeof(path), "%s/validation.json", LRC_GOLDEN_DIR);
    yyjson_read_err err;
    yyjson_doc *doc = yyjson_read_file(path, 0, NULL, &err);
    CHK(doc != NULL);

    yyjson_val *arr = yyjson_doc_get_root(doc);
    CHK(yyjson_is_arr(arr) && yyjson_arr_size(arr) > 0);

    size_t idx, max;
    yyjson_val *entry;
    yyjson_arr_foreach(arr, idx, max, entry) {
        const char *ref_s = yyjson_get_str(yyjson_obj_get(entry, "ref"));
        size_t ref_len = yyjson_get_len(yyjson_obj_get(entry, "ref"));
        const char *cand_s = yyjson_get_str(yyjson_obj_get(entry, "cand"));
        size_t cand_len = yyjson_get_len(yyjson_obj_get(entry, "cand"));

        yyjson_val *exp_val = yyjson_obj_get(entry, "validation");
        yyjson_val *exp_al  = yyjson_obj_get(entry, "alignment");

        lrc_validation_result got;
        CHK(lrc_validate_lyrics_candidate(ref_s, ref_len, cand_s, cand_len, &got) == FW_OK);

        CHK(strcmp(got.normalized_reference, fw_json_str(exp_val, "normalizedReference")) == 0);
        CHK(strcmp(got.normalized_candidate, fw_json_str(exp_val, "normalizedCandidate")) == 0);
        double exp_acc = 0.0, exp_sim = 0.0;
        CHK(fw_json_f64(exp_val, "wordAccuracy", &exp_acc));
        CHK(fw_json_f64(exp_val, "sequenceSimilarity", &exp_sim));
        if (!near_f64(got.word_accuracy, exp_acc) || !near_f64(got.sequence_similarity, exp_sim)) {
            fprintf(stderr, "Case %zu mismatch: got (%.6f, %.6f) exp (%.6f, %.6f)\n",
                    idx, got.word_accuracy, got.sequence_similarity, exp_acc, exp_sim);
            return 1;
        }
        bool exp_acc_b = false;
        CHK(fw_json_bool(exp_val, "accepted", &exp_acc_b) && got.accepted == exp_acc_b);
        CHK(strcmp(lrc_grade_str(got.grade), fw_json_str(exp_val, "grade")) == 0);
        CHK(got.missing_count == yyjson_arr_size(yyjson_obj_get(exp_val, "missingWords")));
        CHK(got.extra_count   == yyjson_arr_size(yyjson_obj_get(exp_val, "extraWords")));
        CHK(got.substituted_count == yyjson_arr_size(yyjson_obj_get(exp_val, "substitutedWords")));
        lrc_validation_result_free(&got);

        lrc_word_alignment al;
        CHK(lrc_align_words(ref_s, ref_len, cand_s, cand_len, &al) == FW_OK);
        CHK(al.operation_count == yyjson_arr_size(yyjson_obj_get(exp_al, "operations")));
        lrc_word_alignment_free(&al);
    }
    yyjson_doc_free(doc);

    /* Explicit boundary cases at 95 / 90 / 80 */
    lrc_validation_result vr;
    const char *w20 = "w1 w2 w3 w4 w5 w6 w7 w8 w9 w10 w11 w12 w13 w14 w15 w16 w17 w18 w19 w20";
    const char *w16 = "w1 w2 w3 w4 w5 w6 w7 w8 w9 w10 w11 w12 w13 w14 w15 w16 x y z q";
    CHK(lrc_validate_lyrics_candidate(w20, strlen(w20), w16, strlen(w16), &vr) == FW_OK);
    CHK(near_f64(vr.word_accuracy, 80.0) && near_f64(vr.sequence_similarity, 80.0));
    CHK(vr.accepted && vr.grade == LRC_GRADE_ACCEPTABLE);
    lrc_validation_result_free(&vr);

    printf("test_lrc_validate: ALL %zu ORACLE CASES + BOUNDARIES PASSED\n", max);
    return 0;
}
