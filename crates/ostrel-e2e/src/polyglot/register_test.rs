use super::*;

use crate::polyglot::fixtures::repository_root;
use crate::polyglot::landed::{FIXTURES_RECIPE, gate_recipe, sdk_landed, signs_of};

#[test]
fn rust_is_never_recorded_as_a_gap() {
    assert_eq!(Register::OF_THE_MATRIX.gap(Language::Rust), None);
}

#[test]
fn every_recorded_gap_says_why_in_a_sentence_of_its_own() {
    for (language, cause) in Register::OF_THE_MATRIX.rows() {
        let reason = cause.why(*language);
        assert!(
            reason.len() > 20 && reason.contains(language.name()),
            "the gap of {language} says only {reason:?}"
        );
    }
}

#[test]
fn the_reason_of_a_port_that_has_not_landed_says_the_sdk_lands_with_its_fixtures() {
    assert_eq!(
        Cause::SdkUnported.why(Language::Java),
        "the Java SDK is built by a work package of its own and has not landed, and its two matrix fixtures \
         land with it"
    );
}

#[test]
fn the_reason_of_a_landed_port_says_the_fixtures_are_the_whole_of_the_gap() {
    assert_eq!(
        Cause::FixturesUnwritten.why(Language::TypeScript),
        "the TypeScript SDK has landed and the matrix needs nothing of it that is missing: its two fixtures \
         are unwritten, and writing them is the whole of the gap"
    );
}

#[test]
fn no_language_is_recorded_twice() {
    let mut recorded: Vec<Language> = Register::OF_THE_MATRIX
        .rows()
        .iter()
        .map(|(language, _cause)| *language)
        .collect();
    let total = recorded.len();
    recorded.sort_unstable();
    recorded.dedup();

    assert_eq!(recorded.len(), total, "{recorded:?}");
}

#[test]
fn a_recorded_language_is_reported_with_its_cause() {
    for (language, cause) in Register::OF_THE_MATRIX.rows() {
        assert_eq!(Register::OF_THE_MATRIX.gap(*language), Some(*cause));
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

    for (language, _cause) in Register::OF_THE_MATRIX.rows() {
        let signs = signs_of(&root, *language)
            .unwrap_or_else(|error| panic!("the repository of {language} cannot be read: {error}"));
        assert_eq!(
            signs.of_a_port_in_the_matrix(),
            Vec::<String>::new(),
            "{language} is recorded as not yet in the matrix: delete its row"
        );
    }
}

/// A row says what stands between its language and the matrix, and the repository is read for which of the
/// two it is: a row that blames the port of an SDK whose tree and whose gate are in the repository fails
/// here, which is what a reason left behind by the work package that landed the SDK looks like.
#[test]
fn the_cause_of_every_recorded_gap_is_the_one_this_repository_shows() {
    let root = repository_root();

    for (language, cause) in Register::OF_THE_MATRIX.rows() {
        let landed = sdk_landed(&root, *language)
            .unwrap_or_else(|error| panic!("the repository of {language} cannot be read: {error}"));
        let shown = if landed {
            Cause::FixturesUnwritten
        } else {
            Cause::SdkUnported
        };
        assert_eq!(
            *cause,
            shown,
            "the gap of {language} is recorded as {cause:?}, and this repository {} its SDK: its tree and \
             `just {}`",
            if landed { "shows" } else { "does not show" },
            gate_recipe(*language)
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
            "{language} is in the matrix and `just {FIXTURES_RECIPE}` does not build its fixtures"
        );
    }
}
