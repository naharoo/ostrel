use super::*;

#[test]
fn rust_is_never_recorded_as_a_gap() {
    assert_eq!(Register::OF_THE_MATRIX.gap(Language::Rust), None);
}

#[test]
fn every_recorded_gap_says_why_in_a_sentence_of_its_own() {
    for (language, reason) in Register::OF_THE_MATRIX.rows() {
        assert!(
            reason.len() > 20,
            "the gap of {language} says only {reason:?}"
        );
    }
}

#[test]
fn no_language_is_recorded_twice() {
    let mut recorded: Vec<Language> = Register::OF_THE_MATRIX
        .rows()
        .iter()
        .map(|(language, _reason)| *language)
        .collect();
    let total = recorded.len();
    recorded.sort_unstable();
    recorded.dedup();

    assert_eq!(recorded.len(), total, "{recorded:?}");
}

#[test]
fn a_recorded_language_is_reported_with_its_reason() {
    for (language, reason) in Register::OF_THE_MATRIX.rows() {
        assert_eq!(Register::OF_THE_MATRIX.gap(*language), Some(*reason));
    }
}

#[test]
fn a_language_no_row_names_is_no_gap() {
    const EMPTY: Register = Register::of(&[]);

    for language in Language::ALL {
        assert_eq!(EMPTY.gap(language), None);
    }
}
