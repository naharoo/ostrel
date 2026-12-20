use super::*;

use crate::polyglot::fixtures::repository_root;
use crate::polyglot::landed::{FIXTURES_RECIPE, signs_of};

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

/// The register claims a language has no fixtures in this repository, and the repository is read to check it:
/// a port that committed its fixture sources, added its line to the recipe or built its fixtures and left its
/// row behind fails here, with no variable set anywhere and nothing built first.
#[test]
fn every_recorded_gap_is_a_language_whose_fixtures_this_repository_does_not_have() {
    let root = repository_root();

    for (language, _reason) in Register::OF_THE_MATRIX.rows() {
        let signs = signs_of(&root, *language)
            .unwrap_or_else(|error| panic!("the repository of {language} cannot be read: {error}"));
        assert_eq!(
            signs.of_a_port_in_the_matrix(),
            Vec::<String>::new(),
            "{language} is recorded as not yet in the matrix: delete its row"
        );
    }
}

/// The other half of the same claim: a language with no row is one the matrix can pair, which needs the
/// fixtures to be committed and the recipe to build them. A port that deletes its row and forgets the recipe
/// line fails here rather than in a cell whose fixture is missing. Rust has no fixture tree of its own: the
/// suite builds its two fixtures beside itself.
#[test]
fn every_language_the_register_does_not_record_has_its_fixtures_and_its_line_of_the_recipe() {
    let root = repository_root();

    for language in Language::ALL {
        if language == Language::Rust || Register::OF_THE_MATRIX.gap(language).is_some() {
            continue;
        }
        let signs = signs_of(&root, language)
            .unwrap_or_else(|error| panic!("the repository of {language} cannot be read: {error}"));
        assert!(
            !signs.sources.is_empty(),
            "{language} is in the matrix and commits no fixture source"
        );
        assert!(
            signs.recipe_builds,
            "{language} is in the matrix and `just {}` does not build its fixtures",
            FIXTURES_RECIPE
        );
    }
}
