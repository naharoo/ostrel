use super::*;

use crate::polyglot::language::Language;

/// The stamp of this build, which every case is derived from.
fn stamp() -> Stamp {
    Stamp::of_the_build().expect("the version of the sdk is a version")
}

/// What the window of the release `case` names makes of the SDK `named`.
fn support_of(case: WindowCase, named: &str) -> SdkSupport {
    window_of(case.release_served(stamp())).support(Some(named))
}

fn announced_by(language: Language) -> String {
    format!("{}/{}", language.sdk_name(), stamp())
}

#[test]
fn the_stamp_of_the_build_is_the_version_the_sdk_announces() {
    let announced: SdkVersion = ostrel_sdk::SDK_VERSION
        .parse()
        .expect("the version of the sdk is a version");

    assert_eq!(stamp().version(), announced);
}

/// The heart of the derivation: every case's release is one the real window treats as the case says. A change
/// to the configured window or to the band `ostrel-core` keeps privately fails here instead of moving a case
/// into another verdict unseen.
#[test]
fn every_case_is_a_release_the_window_treats_as_the_case_says() {
    for case in WindowCase::ALL {
        assert_eq!(
            support_of(case, &announced_by(Language::Rust)),
            case.support(),
            "{case}: the release {} of the stamp {}",
            case.release_served(stamp()),
            stamp()
        );
    }
}

/// The window reads the version of an SDK and nothing else, so the verdict of a case is the same for every
/// language of the matrix: the cases need no fixture of any port to be true.
#[test]
fn the_verdict_of_a_case_is_the_same_for_every_language() {
    for case in WindowCase::ALL {
        for language in Language::ALL {
            assert_eq!(
                support_of(case, &announced_by(language)),
                case.support(),
                "{case}: {language}"
            );
        }
    }
}

#[test]
fn a_release_inside_the_window_is_the_stamps_own() {
    assert_eq!(
        WindowCase::Inside.release_served(stamp()),
        stamp().version()
    );
}

#[test]
fn a_deprecated_release_is_the_first_minor_past_the_window() {
    let released = WindowCase::Deprecated.release_served(stamp());

    assert_eq!(released.major, stamp().version().major);
    assert_eq!(
        released.minor,
        stamp().version().minor + SdkConfig::default().supported_minor_window + 1
    );
}

#[test]
fn a_release_below_the_window_is_the_first_minor_past_the_deprecated_band() {
    let released = WindowCase::BelowTheWindow.release_served(stamp());

    assert_eq!(released.major, stamp().version().major);
    assert_eq!(
        released.minor,
        stamp().version().minor + SdkConfig::default().supported_minor_window + DEPRECATED_BAND + 1
    );
}

#[test]
fn a_release_of_an_earlier_line_is_the_next_major() {
    let released = WindowCase::OfAnEarlierLine.release_served(stamp());

    assert_eq!(released.major, stamp().version().major + 1);
    assert_eq!(released.minor, 0);
}

#[test]
fn no_two_cases_name_the_same_release() {
    let mut released: Vec<SdkVersion> = WindowCase::ALL
        .iter()
        .map(|case| case.release_served(stamp()))
        .collect();
    let all = released.len();
    released.sort();
    released.dedup();

    assert_eq!(released.len(), all, "{released:?}");
}

#[test]
fn no_two_cases_say_the_same_thing() {
    let mut slugs: Vec<&str> = WindowCase::ALL.iter().map(|case| case.slug()).collect();
    let all = slugs.len();
    slugs.sort_unstable();
    slugs.dedup();

    assert_eq!(slugs.len(), all, "{slugs:?}");
}

#[test]
fn every_case_of_the_window_is_in_the_table() {
    for case in [
        WindowCase::Inside,
        WindowCase::Deprecated,
        WindowCase::BelowTheWindow,
        WindowCase::OfAnEarlierLine,
    ] {
        assert!(WindowCase::ALL.contains(&case), "{case}");
    }
}

#[test]
fn a_case_the_window_serves_is_one_it_does_not_refuse() {
    assert_eq!(
        WindowCase::ALL.map(WindowCase::serves),
        [true, true, false, false]
    );
}

/// The text of the refusal is one string in the product: the node writes it and every fixture prints it.
#[test]
fn the_refusal_is_the_message_a_node_gives_an_sdk_it_no_longer_serves() {
    assert_eq!(
        refusal(),
        "the sdk of this request is older than this release of Ostrel serves"
    );
}

/// A node of a case that refuses the stamp refuses it with that message, which is what the fixtures print.
#[test]
fn a_release_that_refuses_the_stamp_refuses_it_with_that_message() {
    for case in WindowCase::ALL.iter().filter(|case| !case.serves()) {
        let rejected = window_of(case.release_served(stamp()))
            .admitted(Some(&announced_by(Language::Rust)))
            .expect_err("a release below the window refuses the stamp");

        assert_eq!(rejected.to_string(), refusal(), "{case}");
    }
}

#[test]
fn a_release_that_serves_the_stamp_admits_it() {
    for case in WindowCase::ALL.iter().filter(|case| case.serves()) {
        let admitted = window_of(case.release_served(stamp()))
            .admitted(Some(&announced_by(Language::Rust)))
            .expect("a release of the window serves the stamp");

        assert_eq!(admitted, case.support(), "{case}");
    }
}
