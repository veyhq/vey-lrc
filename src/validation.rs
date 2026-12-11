//! Isolated lyrics **text-accuracy** validation core.
//!
//! This module compares a candidate lyric text against a reference lyric
//! text (e.g. YouTube Music when available, otherwise a reliable fallback)
//! and decides whether the candidate is accurate enough to be accepted.
//!
//! Scope guarantees:
//! - Only lyric *words* are compared. Timing metadata (word/line
//!   timestamps, LRC synchronization, TTML timing, vocal/audio alignment)
//!   is never consulted, accepted as input, or needed for scoring; callers
//!   must validate on plain text (e.g. `line.text`) and may keep their
//!   timing metadata untouched when storing.
//! - No provider, network, persistence, or UI logic lives here, so this
//!   core stays usable even when individual providers are unavailable.
//! - No dependencies beyond `std` (the crate has no Unicode-normalization
//!   dependency, and this module adds none).
//!
//! # Scoring formulas
//!
//! Let `R` = reference word count, `C` = candidate word count, and
//! `M` = number of reference words matched in the word-level alignment
//! (longest-common-subsequence alignment implemented locally; never a
//! character-similarity heuristic).
//!
//! - `word_accuracy = 100 * M / R`
//!   (fraction of reference words reproduced correctly, in order).
//! - `sequence_similarity = 100 * 2*M / (R + C)`
//!   (symmetric Dice/F1 form of the same alignment; penalizes *extra*
//!   candidate words, which `word_accuracy` alone would forgive).
//!
//! Special cases: both texts empty (after normalization) score
//! `100 / 100`; exactly one empty scores `0 / 0`. Percentages are
//! returned on a `0.0..=100.0` scale (percentage points, not fractions)
//! and are not rounded.
//!
//! # Alignment classification
//!
//! Between two consecutive matched words, the unmatched reference words
//! ("missing") and unmatched candidate words ("extra") are paired in
//! order: the first `k = min(missing, extra)` pairs are reported as
//! substitutions, any remaining reference words as pure missing words,
//! and any remaining candidate words as pure extra words. Hence, with
//! `S` substitutions and `D`/`I` pure missing/extra counts:
//! `R = M + S + D` and `C = M + S + I`.
//!
//! # Acceptance and grades
//!
//! A candidate is accepted iff `word_accuracy >= 80` **and**
//! `sequence_similarity >= 80`. When accepted, the grade is read from the
//! weaker of the two metrics: `>= 95` excellent, `>= 90` high-confidence,
//! `>= 80` acceptable. Anything not accepted grades as `reject`.

use serde::Serialize;

/// Minimum `word_accuracy` (percent) for acceptance.
pub const MIN_WORD_ACCURACY_PERCENT: f64 = 80.0;
/// Minimum `sequence_similarity` (percent) for acceptance.
pub const MIN_SEQUENCE_SIMILARITY_PERCENT: f64 = 80.0;
/// `word_accuracy` at or above this percent (when also accepted) grades excellent.
pub const EXCELLENT_MIN_PERCENT: f64 = 95.0;
/// `word_accuracy` at or above this percent (when also accepted) grades high-confidence.
pub const HIGH_CONFIDENCE_MIN_PERCENT: f64 = 90.0;

/// Confidence grade of a validated candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ValidationGrade {
    Excellent,
    HighConfidence,
    Acceptable,
    Reject,
}

impl ValidationGrade {
    /// Stable string form (`"excellent"`, `"high-confidence"`,
    /// `"acceptable"`, `"reject"`), matching the serde representation.
    pub fn as_str(&self) -> &'static str {
        match self {
            ValidationGrade::Excellent => "excellent",
            ValidationGrade::HighConfidence => "high-confidence",
            ValidationGrade::Acceptable => "acceptable",
            ValidationGrade::Reject => "reject",
        }
    }
}

/// One substituted word pair: `reference_word` was replaced by
/// `candidate_word` at the same aligned position.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubstitutedWord {
    pub reference_word: String,
    pub candidate_word: String,
}

/// One step of a word-level alignment, in text order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum AlignmentOperation {
    /// Reference and candidate word are identical at this position.
    Match { word: String },
    /// Reference word replaced by a different candidate word.
    Substitute {
        reference_word: String,
        candidate_word: String,
    },
    /// Reference word absent from the candidate.
    Missing { word: String },
    /// Candidate word with no reference counterpart.
    Extra { word: String },
}

/// Full word-level alignment of a reference/candidate pair plus the
/// accuracy metrics derived from it (see module docs for formulas).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WordAlignment {
    /// Ordered alignment steps (matches, substitutions, missing, extra).
    pub operations: Vec<AlignmentOperation>,
    /// Words identical in both texts at aligned positions (`M`).
    pub matched_count: usize,
    /// Reference words with no candidate counterpart (pure deletions).
    pub missing_words: Vec<String>,
    /// Candidate words with no reference counterpart (pure insertions).
    pub extra_words: Vec<String>,
    /// Paired missing/extra words at the same aligned position.
    pub substituted_words: Vec<SubstitutedWord>,
    /// Reference word count (`R`).
    pub reference_word_count: usize,
    /// Candidate word count (`C`).
    pub candidate_word_count: usize,
    /// `100 * M / R` (100 when both texts are empty, 0 when only the
    /// reference is empty).
    pub word_accuracy: f64,
    /// `100 * 2*M / (R + C)` (100 when both texts are empty, else 0 for
    /// an empty side with no matches).
    pub sequence_similarity: f64,
}

/// Result of validating one candidate against one reference.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidationResult {
    /// Reference text after [`normalize_lyrics_text`].
    pub normalized_reference: String,
    /// Candidate text after [`normalize_lyrics_text`].
    pub normalized_candidate: String,
    /// Word accuracy percent (`0.0..=100.0`); see module docs.
    pub word_accuracy: f64,
    /// Sequence similarity percent (`0.0..=100.0`); see module docs.
    pub sequence_similarity: f64,
    /// Reference words absent from the candidate (pure deletions;
    /// substituted reference words are in `substituted_words` instead).
    pub missing_words: Vec<String>,
    /// Candidate words with no reference counterpart (pure insertions;
    /// substituted candidate words are in `substituted_words` instead).
    pub extra_words: Vec<String>,
    /// Paired substitutions (reference word -> candidate word).
    pub substituted_words: Vec<SubstitutedWord>,
    /// True iff both metrics are at least 80%.
    pub accepted: bool,
    /// Band of the weaker metric when accepted, else `reject`.
    pub grade: ValidationGrade,
}

/// Normalize lyric text for comparison: compatibility-fold + canonical
/// composition (NFKC repertoire available without extra dependencies,
/// see below), case-folded, whitespace-collapsed, and stripped of
/// punctuation while preserving actual words, their order, and repeated
/// lines/choruses (no de-duplication is performed).
///
/// Punctuation rules: runs of punctuation/symbols act as word separators;
/// an apostrophe between two alphanumeric characters is dropped so
/// `don't` and `dont` compare equal. Both sides are normalized
/// identically, so originally-distinct punctuation never affects scores.
pub fn normalize_lyrics_text(text: &str) -> String {
    tokenize_words(text).join(" ")
}

/// Contract alias with the cross-language (camelCase) name.
#[allow(non_snake_case)]
pub fn normalizeLyricsText(text: &str) -> String {
    normalize_lyrics_text(text)
}

/// Split text into normalized word tokens (the tokens joined by
/// [`normalize_lyrics_text`]).
pub fn tokenize_words(text: &str) -> Vec<String> {
    let folded = fold_and_compose(text);
    // Full lower-casing (per-char mapping, e.g. 'İ' -> "i\u{307}").
    let lowered: Vec<char> = folded.iter().flat_map(|c| c.to_lowercase()).collect();

    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    for (i, &c) in lowered.iter().enumerate() {
        if is_apostrophe_like(c)
            && !current.is_empty()
            && lowered.get(i + 1).is_some_and(|n| n.is_alphanumeric())
        {
            // Intra-word apostrophe ("don't" -> "dont"): not a separator.
            continue;
        }
        match c {
            // Full case-folding that `to_lowercase` alone misses.
            '\u{00DF}' => current.push_str("ss"), // ß -> ss ("straße" == "STRASSE")
            '\u{03C2}' => current.push('\u{03C3}'), // final sigma ς -> σ
            _ if c.is_alphanumeric() => current.push(c),
            _ if is_combining_mark(c) => {
                if !current.is_empty() {
                    // Uncomposed combining sequence: keep attached so the
                    // same input form tokenizes identically on both sides.
                    current.push(c);
                }
            }
            _ => {
                // Whitespace or any other punctuation/symbol: separator.
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Align two lyric texts word-by-word (LCS alignment on normalized
/// tokens) and compute accuracy metrics. Timing data is neither taken
/// nor used.
pub fn align_words(reference_text: &str, candidate_text: &str) -> WordAlignment {
    let reference = tokenize_words(reference_text);
    let candidate = tokenize_words(candidate_text);
    align_tokens(&reference, &candidate)
}

/// Contract alias with the cross-language (camelCase) name.
#[allow(non_snake_case)]
pub fn alignWords(reference_text: &str, candidate_text: &str) -> WordAlignment {
    align_words(reference_text, candidate_text)
}

/// Validate a candidate lyric text against a reference lyric text.
///
/// Returns normalized forms, both metrics, the missing/extra/substituted
/// breakdown, acceptance (`word_accuracy >= 80 && sequence_similarity
/// >= 80`), and the grade. Never uses timestamps/timing/LRC-sync/TTML.
pub fn validate_lyrics_candidate(reference_text: &str, candidate_text: &str) -> ValidationResult {
    let reference = tokenize_words(reference_text);
    let candidate = tokenize_words(candidate_text);
    let alignment = align_tokens(&reference, &candidate);
    let accepted = alignment.word_accuracy >= MIN_WORD_ACCURACY_PERCENT
        && alignment.sequence_similarity >= MIN_SEQUENCE_SIMILARITY_PERCENT;
    ValidationResult {
        normalized_reference: reference.join(" "),
        normalized_candidate: candidate.join(" "),
        word_accuracy: alignment.word_accuracy,
        sequence_similarity: alignment.sequence_similarity,
        missing_words: alignment.missing_words,
        extra_words: alignment.extra_words,
        substituted_words: alignment.substituted_words,
        accepted,
        grade: grade_for(
            alignment.word_accuracy,
            alignment.sequence_similarity,
            accepted,
        ),
    }
}

/// Contract alias with the cross-language (camelCase) name.
#[allow(non_snake_case)]
pub fn validateLyricsCandidate(reference_text: &str, candidate_text: &str) -> ValidationResult {
    validate_lyrics_candidate(reference_text, candidate_text)
}

fn grade_for(word_accuracy: f64, sequence_similarity: f64, accepted: bool) -> ValidationGrade {
    if !accepted {
        return ValidationGrade::Reject;
    }
    let weaker = word_accuracy.min(sequence_similarity);
    if weaker >= EXCELLENT_MIN_PERCENT {
        ValidationGrade::Excellent
    } else if weaker >= HIGH_CONFIDENCE_MIN_PERCENT {
        ValidationGrade::HighConfidence
    } else {
        // Accepted implies both metrics >= 80.
        ValidationGrade::Acceptable
    }
}

fn percentages(matched: usize, reference_count: usize, candidate_count: usize) -> (f64, f64) {
    if reference_count == 0 && candidate_count == 0 {
        return (100.0, 100.0);
    }
    if reference_count == 0 {
        // No reference to verify against: never report verified accuracy.
        return (0.0, 0.0);
    }
    // Multiply before dividing so exact boundary ratios (e.g. 16/20)
    // land exactly on 80.0 rather than 79.999... in floating point.
    let word_accuracy = matched as f64 * 100.0 / reference_count as f64;
    let sequence_similarity =
        2.0 * matched as f64 * 100.0 / (reference_count + candidate_count) as f64;
    (word_accuracy, sequence_similarity)
}

// ---------------------------------------------------------------------
// Word-level LCS alignment (implemented locally, O(R*C) time/space).
// ---------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum RawStep {
    Match(usize, usize), // (reference idx, candidate idx)
    Missing(usize),      // reference idx
    Extra(usize),        // candidate idx
}

fn align_tokens(reference: &[String], candidate: &[String]) -> WordAlignment {
    let (n, m) = (reference.len(), candidate.len());

    // DP table of LCS lengths. Lyrics are at most a few thousand words,
    // so the quadratic table stays small; repeated choruses are handled
    // naturally because matching is positional, not set-based.
    let width = m + 1;
    let mut dp = vec![0u32; (n + 1) * width];
    for i in 1..=n {
        for j in 1..=m {
            dp[i * width + j] = if reference[i - 1] == candidate[j - 1] {
                dp[(i - 1) * width + (j - 1)] + 1
            } else {
                dp[(i - 1) * width + j].max(dp[i * width + (j - 1)])
            };
        }
    }

    // Backtrack, preferring deletions on ties (deterministic output).
    let mut reversed: Vec<RawStep> = Vec::with_capacity(n + m);
    let (mut i, mut j) = (n, m);
    while i > 0 || j > 0 {
        if i > 0 && j > 0 && reference[i - 1] == candidate[j - 1] {
            reversed.push(RawStep::Match(i - 1, j - 1));
            i -= 1;
            j -= 1;
        } else if j > 0 && (i == 0 || dp[i * width + (j - 1)] > dp[(i - 1) * width + j]) {
            reversed.push(RawStep::Extra(j - 1));
            j -= 1;
        } else {
            reversed.push(RawStep::Missing(i - 1));
            i -= 1;
        }
    }
    let steps: Vec<RawStep> = reversed.into_iter().rev().collect();

    // Classify: within each gap between matches, pair missing/extra
    // words in order as substitutions; leftovers stay missing/extra.
    let mut operations = Vec::new();
    let mut missing_words = Vec::new();
    let mut extra_words = Vec::new();
    let mut substituted_words = Vec::new();
    let mut matched_count = 0usize;
    let mut gap_missing: Vec<&String> = Vec::new();
    let mut gap_extra: Vec<&String> = Vec::new();

    fn flush_gap<'a>(
        gap_missing: &mut Vec<&'a String>,
        gap_extra: &mut Vec<&'a String>,
        operations: &mut Vec<AlignmentOperation>,
        missing_words: &mut Vec<String>,
        extra_words: &mut Vec<String>,
        substituted_words: &mut Vec<SubstitutedWord>,
    ) {
        let pairs = gap_missing.len().min(gap_extra.len());
        for k in 0..pairs {
            let substitution = SubstitutedWord {
                reference_word: gap_missing[k].clone(),
                candidate_word: gap_extra[k].clone(),
            };
            operations.push(AlignmentOperation::Substitute {
                reference_word: substitution.reference_word.clone(),
                candidate_word: substitution.candidate_word.clone(),
            });
            substituted_words.push(substitution);
        }
        // Paired words above are consumed as substitutions; only the
        // unpaired remainders are pure missing/extra words.
        let missing_rest: Vec<&String> = gap_missing.drain(pairs..).collect();
        gap_missing.clear();
        for word in missing_rest {
            operations.push(AlignmentOperation::Missing { word: word.clone() });
            missing_words.push(word.clone());
        }
        let extra_rest: Vec<&String> = gap_extra.drain(pairs..).collect();
        gap_extra.clear();
        for word in extra_rest {
            operations.push(AlignmentOperation::Extra { word: word.clone() });
            extra_words.push(word.clone());
        }
    }

    for step in &steps {
        match step {
            RawStep::Match(ri, _) => {
                flush_gap(
                    &mut gap_missing,
                    &mut gap_extra,
                    &mut operations,
                    &mut missing_words,
                    &mut extra_words,
                    &mut substituted_words,
                );
                matched_count += 1;
                operations.push(AlignmentOperation::Match {
                    word: reference[*ri].clone(),
                });
            }
            RawStep::Missing(ri) => gap_missing.push(&reference[*ri]),
            RawStep::Extra(ci) => gap_extra.push(&candidate[*ci]),
        }
    }
    flush_gap(
        &mut gap_missing,
        &mut gap_extra,
        &mut operations,
        &mut missing_words,
        &mut extra_words,
        &mut substituted_words,
    );

    let (word_accuracy, sequence_similarity) = percentages(matched_count, n, m);
    WordAlignment {
        operations,
        matched_count,
        missing_words,
        extra_words,
        substituted_words,
        reference_word_count: n,
        candidate_word_count: m,
        word_accuracy,
        sequence_similarity,
    }
}

// ---------------------------------------------------------------------
// Std-only NFKC-style folding: compatibility mapping followed by
// canonical composition for the Latin / Greek / Cyrillic repertoire
// found in lyrics. Characters outside this repertoire pass through
// unchanged, identically on both sides, so comparisons stay stable.
// ---------------------------------------------------------------------

fn is_combining_mark(c: char) -> bool {
    matches!(c,
        '\u{0300}'..='\u{036F}'
        | '\u{1AB0}'..='\u{1AFF}'
        | '\u{1DC0}'..='\u{1DFF}'
        | '\u{20D0}'..='\u{20FF}'
        | '\u{FE20}'..='\u{FEFF}')
}

fn is_apostrophe_like(c: char) -> bool {
    matches!(
        c,
        '\'' | '\u{2018}' | '\u{2019}' | '\u{02BC}' | '`' | '\u{FF07}'
    )
}

fn fold_and_compose(text: &str) -> Vec<char> {
    let mut expanded: Vec<char> = Vec::with_capacity(text.len());
    for c in text.chars() {
        push_compatibility(&mut expanded, c);
    }
    let mut out: Vec<char> = Vec::with_capacity(expanded.len());
    for c in expanded {
        if is_combining_mark(c)
            && let Some(last) = out.last_mut()
            && let Some(composed) = compose_pair(*last, c)
        {
            *last = composed;
            continue;
        }
        out.push(c);
    }
    out
}

/// Compatibility decomposition subset (NFKC): fullwidth forms, ligatures,
/// enclosed/superscript/subscript digits, vulgar fractions, exotic
/// spaces, zero-width characters, micro sign, long s.
fn push_compatibility(out: &mut Vec<char>, c: char) {
    match c {
        '\u{00A0}' | '\u{2000}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}' => {
            out.push(' ')
        }
        '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}' | '\u{00AD}' => {}
        '\u{FF01}'..='\u{FF5E}' => {
            if let Some(ascii) = char::from_u32(c as u32 - 0xFEE0) {
                out.push(ascii);
            }
        }
        '\u{FB00}' => out.extend("ff".chars()),
        '\u{FB01}' => out.extend("fi".chars()),
        '\u{FB02}' => out.extend("fl".chars()),
        '\u{FB03}' => out.extend("ffi".chars()),
        '\u{FB04}' => out.extend("ffl".chars()),
        '\u{FB05}' | '\u{FB06}' => out.extend("st".chars()),
        '\u{00B5}' => out.push('\u{03BC}'), // micro sign -> Greek mu
        '\u{017F}' => out.push('s'),        // long s -> s
        '\u{00B2}' => out.push('2'),
        '\u{00B3}' => out.push('3'),
        '\u{00B9}' => out.push('1'),
        '\u{2070}' => out.push('0'),
        '\u{2074}'..='\u{2079}' => out.push(char::from_digit(c as u32 - 0x2070, 10).unwrap()),
        '\u{2080}'..='\u{2089}' => out.push(char::from_digit(c as u32 - 0x2080, 10).unwrap()),
        '\u{2460}'..='\u{2473}' => {
            // Circled digits 1..=20.
            out.extend((c as u32 - 0x2460 + 1).to_string().chars())
        }
        '\u{00BC}' => out.extend("1/4".chars()),
        '\u{00BD}' => out.extend("1/2".chars()),
        '\u{00BE}' => out.extend("3/4".chars()),
        '\u{2153}' => out.extend("1/3".chars()),
        '\u{2154}' => out.extend("2/3".chars()),
        '\u{215B}' => out.extend("1/8".chars()),
        '\u{215C}' => out.extend("3/8".chars()),
        '\u{215D}' => out.extend("5/8".chars()),
        '\u{215E}' => out.extend("7/8".chars()),
        _ => out.push(c),
    }
}

/// Canonical composition for base + combining mark pairs (subset; see
/// module docs). Returns the single precomposed character when known.
fn compose_pair(base: char, mark: char) -> Option<char> {
    // Latin-1 accents on vowels / Ñ / Ý, by explicit codepoint.
    if let Some(cp) = latin1_composed(base, mark) {
        return char::from_u32(cp);
    }
    // Latin Extended-A pairs: (uppercase base, mark, uppercase composed);
    // the lowercase composed form is the next codepoint (e.g. Ā/ā).
    const EXTENDED_A: &[(char, char, u32)] = &[
        ('A', '\u{0304}', 0x0100),
        ('A', '\u{0306}', 0x0102),
        ('A', '\u{0328}', 0x0104),
        ('C', '\u{0301}', 0x0106),
        ('C', '\u{0302}', 0x0108),
        ('C', '\u{0307}', 0x010A),
        ('C', '\u{030C}', 0x010C),
        ('D', '\u{030C}', 0x010E),
        ('E', '\u{0304}', 0x0112),
        ('E', '\u{0306}', 0x0114),
        ('E', '\u{0307}', 0x0116),
        ('E', '\u{0328}', 0x0118),
        ('E', '\u{030C}', 0x011A),
        ('G', '\u{0302}', 0x011C),
        ('G', '\u{0306}', 0x011E),
        ('G', '\u{0307}', 0x0120),
        ('G', '\u{0327}', 0x0122),
        ('H', '\u{0302}', 0x0124),
        ('I', '\u{0303}', 0x0128),
        ('I', '\u{0304}', 0x012A),
        ('I', '\u{0306}', 0x012C),
        ('I', '\u{0328}', 0x012E),
        ('J', '\u{0302}', 0x0134),
        ('K', '\u{0327}', 0x0136),
        ('L', '\u{0301}', 0x0139),
        ('L', '\u{0327}', 0x013B),
        ('L', '\u{030C}', 0x013D),
        ('N', '\u{0301}', 0x0143),
        ('N', '\u{0327}', 0x0145),
        ('N', '\u{030C}', 0x0147),
        ('O', '\u{0304}', 0x014C),
        ('O', '\u{0306}', 0x014E),
        ('O', '\u{030B}', 0x0150),
        ('R', '\u{0301}', 0x0154),
        ('R', '\u{030C}', 0x0158),
        ('S', '\u{0301}', 0x015A),
        ('S', '\u{0302}', 0x015C),
        ('S', '\u{0327}', 0x015E),
        ('S', '\u{030C}', 0x0160),
        ('T', '\u{0327}', 0x0162),
        ('T', '\u{030C}', 0x0164),
        ('U', '\u{0303}', 0x0168),
        ('U', '\u{0304}', 0x016A),
        ('U', '\u{0306}', 0x016C),
        ('U', '\u{030A}', 0x016E),
        ('U', '\u{030B}', 0x0170),
        ('U', '\u{0328}', 0x0172),
        ('Y', '\u{0302}', 0x0176),
        ('Z', '\u{0301}', 0x0179),
        ('Z', '\u{0307}', 0x017B),
        ('Z', '\u{030C}', 0x017D),
        ('O', '\u{031B}', 0x01A0),
        ('U', '\u{031B}', 0x01AF),
    ];
    let upper = base.to_ascii_uppercase();
    for &(b, m, cp) in EXTENDED_A {
        if upper == b && mark == m && base.is_ascii_alphabetic() {
            return char::from_u32(if base.is_ascii_lowercase() {
                cp + 1
            } else {
                cp
            });
        }
    }
    if base == 'I' && mark == '\u{0307}' {
        return Some('\u{0130}'); // İ (capital only; i + dot above has no precomposed form)
    }
    match (base, mark) {
        // Greek: tonos and dialytika (incl. two-step ΐ/ΰ).
        ('\u{0391}', '\u{0301}') => Some('\u{0386}'),
        ('\u{0395}', '\u{0301}') => Some('\u{0388}'),
        ('\u{0397}', '\u{0301}') => Some('\u{0389}'),
        ('\u{0399}', '\u{0301}') => Some('\u{038A}'),
        ('\u{0399}', '\u{0308}') => Some('\u{03AA}'),
        ('\u{039F}', '\u{0301}') => Some('\u{038C}'),
        ('\u{03A5}', '\u{0301}') => Some('\u{038E}'),
        ('\u{03A5}', '\u{0308}') => Some('\u{03AB}'),
        ('\u{03A9}', '\u{0301}') => Some('\u{038F}'),
        ('\u{03B1}', '\u{0301}') => Some('\u{03AC}'),
        ('\u{03B5}', '\u{0301}') => Some('\u{03AD}'),
        ('\u{03B7}', '\u{0301}') => Some('\u{03AE}'),
        ('\u{03B9}', '\u{0301}') => Some('\u{03AF}'),
        ('\u{03B9}', '\u{0308}') => Some('\u{03CA}'),
        ('\u{03BF}', '\u{0301}') => Some('\u{03CC}'),
        ('\u{03C5}', '\u{0301}') => Some('\u{03CD}'),
        ('\u{03C5}', '\u{0308}') => Some('\u{03CB}'),
        ('\u{03C9}', '\u{0301}') => Some('\u{03CE}'),
        ('\u{03CA}', '\u{0301}') => Some('\u{0390}'), // ΐ
        ('\u{03CB}', '\u{0301}') => Some('\u{03B0}'), // ΰ
        // Cyrillic: Ё/ё, Й/й, Ukrainian І/і, Ї/ї, Ґ/ґ.
        ('\u{0415}', '\u{0308}') => Some('\u{0401}'),
        ('\u{0435}', '\u{0308}') => Some('\u{0451}'),
        ('\u{0418}', '\u{0306}') => Some('\u{0419}'),
        ('\u{0438}', '\u{0306}') => Some('\u{0439}'),
        ('\u{0418}', '\u{0301}') => Some('\u{0406}'),
        ('\u{0438}', '\u{0301}') => Some('\u{0456}'),
        ('\u{0406}', '\u{0308}') => Some('\u{0407}'),
        ('\u{0456}', '\u{0308}') => Some('\u{0457}'),
        ('\u{0413}', '\u{0306}') => Some('\u{0402}'),
        ('\u{0433}', '\u{0306}') => Some('\u{0491}'),
        _ => None,
    }
}

fn latin1_composed(base: char, mark: char) -> Option<u32> {
    let upper = base.to_ascii_uppercase();
    let cp: u32 = match (upper, mark) {
        ('A', '\u{0300}') => 0x00C0,
        ('A', '\u{0301}') => 0x00C1,
        ('A', '\u{0302}') => 0x00C2,
        ('A', '\u{0303}') => 0x00C3,
        ('A', '\u{0308}') => 0x00C4,
        ('A', '\u{030A}') => 0x00C5,
        ('E', '\u{0300}') => 0x00C8,
        ('E', '\u{0301}') => 0x00C9,
        ('E', '\u{0302}') => 0x00CA,
        ('E', '\u{0308}') => 0x00CB,
        ('I', '\u{0300}') => 0x00CC,
        ('I', '\u{0301}') => 0x00CD,
        ('I', '\u{0302}') => 0x00CE,
        ('I', '\u{0308}') => 0x00CF,
        ('N', '\u{0303}') => 0x00D1,
        ('O', '\u{0300}') => 0x00D2,
        ('O', '\u{0301}') => 0x00D3,
        ('O', '\u{0302}') => 0x00D4,
        ('O', '\u{0303}') => 0x00D5,
        ('O', '\u{0308}') => 0x00D6,
        ('U', '\u{0300}') => 0x00D9,
        ('U', '\u{0301}') => 0x00DA,
        ('U', '\u{0302}') => 0x00DB,
        ('U', '\u{0308}') => 0x00DC,
        ('Y', '\u{0301}') => 0x00DD,
        ('Y', '\u{0308}') if base == 'Y' => 0x0178,
        ('Y', '\u{0308}') => 0x00FF, // ÿ (lowercase form is not 0x0178 + 0x20)
        _ => return None,
    };
    // Latin-1 lowercase letters sit exactly 0x20 above the capitals,
    // except Ÿ/ÿ which are handled explicitly above.
    if base.is_ascii_lowercase() && (0x00C0..=0x00DD).contains(&cp) {
        Some(cp + 0x20)
    } else {
        Some(cp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "expected {expected}, got {actual}"
        );
    }

    // (reference word count, substitutions) with equal-length texts, so
    // word_accuracy == sequence_similarity == matched / count.
    fn equal_length_case(count: usize, substitutions: usize) -> (String, String) {
        let reference: Vec<String> = (0..count).map(|i| format!("w{i}")).collect();
        let mut candidate = reference.clone();
        for k in 0..substitutions {
            let idx = count - 1 - k;
            candidate[idx] = format!("x{idx}");
        }
        (reference.join(" "), candidate.join(" "))
    }

    // ---------------- normalization ----------------

    #[test]
    fn normalization_is_case_whitespace_and_punctuation_insensitive() {
        assert_eq!(
            normalize_lyrics_text("  Hello,\n\t WORLD!  "),
            "hello world"
        );
        assert_eq!(
            normalize_lyrics_text("Hello... world?! (now)"),
            normalize_lyrics_text("hello world now")
        );
        assert_eq!(
            normalize_lyrics_text("hello\u{00A0}\u{2003}world"),
            "hello world"
        );
    }

    #[test]
    fn normalization_drops_intraword_apostrophes() {
        assert_eq!(normalize_lyrics_text("I don't stop"), "i dont stop");
        assert_eq!(normalize_lyrics_text("I don\u{2019}t stop"), "i dont stop");
        assert_eq!(normalize_lyrics_text("rock 'n' roll"), "rock n roll");
    }

    #[test]
    fn normalization_composes_decomposed_unicode() {
        // Precomposed vs base + combining mark must normalize identically.
        assert_eq!(normalize_lyrics_text("Caf\u{00E9}"), "caf\u{00E9}");
        assert_eq!(normalize_lyrics_text("Cafe\u{0301}"), "caf\u{00E9}");
        assert_eq!(
            normalize_lyrics_text("na\u{00EF}ve"),
            normalize_lyrics_text("nai\u{0308}ve")
        );
        assert_eq!(
            normalize_lyrics_text("Z\u{00FC}rich"),
            normalize_lyrics_text("Zu\u{0308}rich")
        );
        assert_eq!(
            normalize_lyrics_text("Espa\u{00F1}a"),
            normalize_lyrics_text("Espan\u{0303}a")
        );
        assert_eq!(
            normalize_lyrics_text("\u{0435}\u{0308}lka"),
            normalize_lyrics_text("\u{0451}lka")
        );
    }

    #[test]
    fn normalization_applies_compatibility_folding() {
        // Fullwidth letters + ideographic space (NFKC compatibility).
        assert_eq!(
            normalize_lyrics_text(
                "\u{FF28}\u{FF45}\u{FF4C}\u{FF4C}\u{FF4F}\u{3000}\u{FF37}\u{FF4F}\u{FF52}\u{FF4C}\u{FF44}"
            ),
            "hello world"
        );
        // Latin ligature ﬁ -> fi.
        assert_eq!(normalize_lyrics_text("\u{FB01}nally"), "finally");
        // Full case folding: ß -> ss.
        assert_eq!(normalize_lyrics_text("Stra\u{00DF}e"), "strasse");
        assert_eq!(normalize_lyrics_text("STRASSE"), "strasse");
    }

    #[test]
    fn normalization_preserves_word_order_and_repeated_lines() {
        // Repeated choruses/lines are NOT de-duplicated.
        assert_eq!(normalize_lyrics_text("la la\nla LA"), "la la la la");
        assert_eq!(normalize_lyrics_text("b a b a"), "b a b a");
        let repeated = "sing it again\nsing it again";
        let result = validate_lyrics_candidate(repeated, repeated);
        close(result.word_accuracy, 100.0);
        assert!(result.accepted);
    }

    // ---------------- alignment classification ----------------

    #[test]
    fn alignment_classifies_missing_extra_and_substituted() {
        let result = validate_lyrics_candidate("the cat sat on the mat", "the dog sat on mat");
        assert_eq!(
            result.substituted_words,
            vec![SubstitutedWord {
                reference_word: "cat".into(),
                candidate_word: "dog".into(),
            }]
        );
        assert_eq!(result.missing_words, vec!["the".to_string()]);
        assert!(result.extra_words.is_empty());
        // 4 matched of 6 reference words; sequence uses both lengths (6, 5).
        close(result.word_accuracy, 400.0 / 6.0);
        close(result.sequence_similarity, 800.0 / 11.0);
        assert!(!result.accepted);
        assert_eq!(result.grade, ValidationGrade::Reject);
    }

    #[test]
    fn alignment_partitions_counts() {
        // Invariant: R = M + S + D and C = M + S + I for mixed edits.
        let alignment = align_words("a b c d e f", "a x c y f g");
        assert_eq!(
            alignment.reference_word_count,
            alignment.matched_count
                + alignment.substituted_words.len()
                + alignment.missing_words.len()
        );
        assert_eq!(
            alignment.candidate_word_count,
            alignment.matched_count
                + alignment.substituted_words.len()
                + alignment.extra_words.len()
        );
    }

    #[test]
    fn alignment_operations_are_in_text_order() {
        let alignment = align_words("the cat sat", "the dog sat quickly");
        assert_eq!(
            alignment.operations,
            vec![
                AlignmentOperation::Match { word: "the".into() },
                AlignmentOperation::Substitute {
                    reference_word: "cat".into(),
                    candidate_word: "dog".into(),
                },
                AlignmentOperation::Match { word: "sat".into() },
                AlignmentOperation::Extra {
                    word: "quickly".into()
                },
            ]
        );
        assert_eq!(alignment.matched_count, 2);
    }

    #[test]
    fn pure_missing_and_pure_extra_words() {
        let missing = validate_lyrics_candidate("one two three four", "one two three");
        assert_eq!(missing.missing_words, vec!["four".to_string()]);
        assert!(missing.extra_words.is_empty() && missing.substituted_words.is_empty());
        close(missing.word_accuracy, 75.0);
        assert!(!missing.accepted);

        let extra =
            validate_lyrics_candidate("one two three four five", "one two X three four five");
        assert_eq!(extra.extra_words, vec!["x".to_string()]);
        assert!(extra.missing_words.is_empty() && extra.substituted_words.is_empty());
        close(extra.word_accuracy, 100.0);
        close(extra.sequence_similarity, 1000.0 / 11.0);
        assert!(extra.accepted);
        assert_eq!(extra.grade, ValidationGrade::HighConfidence);
    }

    // ---------------- empty / identical ----------------

    #[test]
    fn identical_texts_score_100_and_accept() {
        let result = validate_lyrics_candidate("Same words here!", "same   WORDS here");
        close(result.word_accuracy, 100.0);
        close(result.sequence_similarity, 100.0);
        assert!(result.accepted);
        assert_eq!(result.grade, ValidationGrade::Excellent);
        assert_eq!(result.normalized_reference, "same words here");
        assert_eq!(result.normalized_candidate, "same words here");
    }

    #[test]
    fn empty_texts_are_handled_without_pretending_verification() {
        // Both empty: identical, vacuously 100.
        let both = validate_lyrics_candidate("", "   \n ");
        close(both.word_accuracy, 100.0);
        close(both.sequence_similarity, 100.0);
        assert!(both.accepted);

        // Empty candidate: everything missing, rejected.
        let no_candidate = validate_lyrics_candidate("some words", "");
        close(no_candidate.word_accuracy, 0.0);
        close(no_candidate.sequence_similarity, 0.0);
        assert!(!no_candidate.accepted);
        assert_eq!(no_candidate.grade, ValidationGrade::Reject);
        assert_eq!(
            no_candidate.missing_words,
            vec!["some".to_string(), "words".to_string()]
        );

        // Empty reference: accuracy cannot be verified -> 0, rejected.
        let no_reference = validate_lyrics_candidate("", "some words");
        close(no_reference.word_accuracy, 0.0);
        close(no_reference.sequence_similarity, 0.0);
        assert!(!no_reference.accepted);
        assert_eq!(
            no_reference.extra_words,
            vec!["some".to_string(), "words".to_string()]
        );

        // Punctuation-only texts normalize to empty on both sides.
        let punct = validate_lyrics_candidate("...", "?!");
        close(punct.word_accuracy, 100.0);
        assert!(punct.accepted);
    }

    // ---------------- thresholds & grades ----------------

    #[test]
    fn boundary_grades_at_95_90_85_80() {
        // Equal lengths => both metrics equal; boundaries are exact.
        let (r, c) = equal_length_case(20, 1); // 95%
        let res = validate_lyrics_candidate(&r, &c);
        close(res.word_accuracy, 95.0);
        assert!(res.accepted);
        assert_eq!(res.grade, ValidationGrade::Excellent);

        let (r, c) = equal_length_case(20, 2); // 90%
        let res = validate_lyrics_candidate(&r, &c);
        close(res.word_accuracy, 90.0);
        assert_eq!(res.grade, ValidationGrade::HighConfidence);

        let (r, c) = equal_length_case(20, 3); // 85%
        let res = validate_lyrics_candidate(&r, &c);
        close(res.word_accuracy, 85.0);
        assert!(res.accepted);
        assert_eq!(res.grade, ValidationGrade::Acceptable);

        let (r, c) = equal_length_case(20, 4); // exactly 80%: accepted
        let res = validate_lyrics_candidate(&r, &c);
        close(res.word_accuracy, 80.0);
        close(res.sequence_similarity, 80.0);
        assert!(res.accepted);
        assert_eq!(res.grade, ValidationGrade::Acceptable);
        assert_eq!(res.substituted_words.len(), 4);
    }

    #[test]
    fn boundaries_just_below_each_grade_band() {
        let (r, c) = equal_length_case(100, 6); // 94%
        let res = validate_lyrics_candidate(&r, &c);
        close(res.word_accuracy, 94.0);
        assert_eq!(res.grade, ValidationGrade::HighConfidence);

        let (r, c) = equal_length_case(100, 11); // 89%
        let res = validate_lyrics_candidate(&r, &c);
        close(res.word_accuracy, 89.0);
        assert!(res.accepted);
        assert_eq!(res.grade, ValidationGrade::Acceptable);

        let (r, c) = equal_length_case(100, 21); // 79%: below acceptance
        let res = validate_lyrics_candidate(&r, &c);
        close(res.word_accuracy, 79.0);
        close(res.sequence_similarity, 79.0);
        assert!(!res.accepted);
        assert_eq!(res.grade, ValidationGrade::Reject);
    }

    #[test]
    fn sequence_similarity_safeguard_rejects_bloated_candidates() {
        // Every reference word present (word_accuracy 100) but candidate
        // carries 6 extra words: sequence similarity drops below 80.
        let reference = "one two three four five six seven eight nine ten";
        let candidate = "one two three four five six seven eight nine ten e1 e2 e3 e4 e5 e6";
        let res = validate_lyrics_candidate(reference, candidate);
        close(res.word_accuracy, 100.0);
        close(res.sequence_similarity, 2000.0 / 26.0);
        assert!(!res.accepted, "extra-word bloat must fail the safeguard");
        assert_eq!(res.grade, ValidationGrade::Reject);
        assert_eq!(res.extra_words.len(), 6);
    }

    #[test]
    fn word_accuracy_floor_rejects_even_when_sequence_similarity_passes() {
        // 15 of 20 reference words matched, none extra:
        // word_accuracy 75 (< 80) while sequence similarity is ~85.7.
        let (reference, _) = equal_length_case(20, 0);
        let candidate = (0..15)
            .map(|i| format!("w{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let res = validate_lyrics_candidate(&reference, &candidate);
        close(res.word_accuracy, 75.0);
        close(res.sequence_similarity, 3000.0 / 35.0);
        assert!(res.sequence_similarity >= MIN_SEQUENCE_SIMILARITY_PERCENT);
        assert!(!res.accepted);
        assert_eq!(res.missing_words.len(), 5);
    }

    #[test]
    fn repeated_lines_count_with_multiplicity() {
        // Deleting a repeated chorus line loses 2 of 4 words: 50%.
        let res = validate_lyrics_candidate("la la la la", "la la");
        close(res.word_accuracy, 50.0);
        assert!(!res.accepted);
        assert_eq!(res.missing_words, vec!["la".to_string(), "la".to_string()]);
    }

    // ---------------- contract shape ----------------

    #[test]
    fn result_serializes_with_camel_case_contract_fields() {
        let (_r, c) = equal_length_case(10, 1); // 90% -> high-confidence
        let (r, _) = equal_length_case(10, 0);
        let res = validate_lyrics_candidate(&r, &c);
        let json = serde_json::to_value(&res).expect("serializes");
        for field in [
            "normalizedReference",
            "normalizedCandidate",
            "wordAccuracy",
            "sequenceSimilarity",
            "missingWords",
            "extraWords",
            "substitutedWords",
            "accepted",
            "grade",
        ] {
            assert!(json.get(field).is_some(), "missing field {field} in {json}");
        }
        assert_eq!(json["grade"], serde_json::json!("high-confidence"));
        assert_eq!(res.grade.as_str(), "high-confidence");
        assert_eq!(
            json["substitutedWords"][0]["referenceWord"],
            serde_json::json!("w9")
        );
        assert_eq!(
            json["substitutedWords"][0]["candidateWord"],
            serde_json::json!("x9")
        );
    }

    #[test]
    fn camel_case_contract_aliases_match_snake_case() {
        assert_eq!(
            normalizeLyricsText("Hello, World"),
            normalize_lyrics_text("Hello, World")
        );
        assert_eq!(
            alignWords("a b", "a c").operations.len(),
            align_words("a b", "a c").operations.len()
        );
        assert_eq!(
            validateLyricsCandidate("a b", "a b"),
            validate_lyrics_candidate("a b", "a b")
        );
    }
}
