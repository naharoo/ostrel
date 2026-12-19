use super::Admission::{Admitted, MalformedRange, MalformedRuntime, Outside};
use super::*;

#[test]
fn a_range_admits_the_release_it_names_and_the_later_ones_of_its_compatibility_line() {
    for (required, runtime) in [
        ("^0.1.0", "0.1.0"),
        ("^0.1.0", "0.1.7"),
        ("^0.1.3", "0.1.3"),
        ("^1.2.3", "1.2.3"),
        ("^1.2.3", "1.2.4"),
        ("^1.2.3", "1.3.0"),
        ("^1.2.3", "1.99.99"),
        ("^0.0.3", "0.0.3"),
        ("^0.1.0", "0.1.0+build.5"),
    ] {
        assert_eq!(
            admission(required, runtime),
            Admitted,
            "{required} {runtime}"
        );
    }
}

#[test]
fn a_range_excludes_the_releases_below_its_lower_bound() {
    for (required, runtime) in [
        ("^0.1.1", "0.1.0"),
        ("^0.1.3", "0.1.2"),
        ("^1.2.3", "1.2.2"),
        ("^1.2.3", "1.1.9"),
        ("^1.2.3", "0.9.9"),
        ("^0.1.0", "0.0.9"),
    ] {
        assert_eq!(
            admission(required, runtime),
            Outside,
            "{required} {runtime}"
        );
    }
}

#[test]
fn a_range_excludes_the_releases_at_and_above_its_upper_bound() {
    for (required, runtime) in [
        ("^0.1.0", "0.2.0"),
        ("^0.1.9", "0.2.0"),
        ("^1.2.3", "2.0.0"),
        ("^1.2.3", "3.0.0"),
        ("^0.0.3", "0.0.4"),
        ("^0.0.3", "0.1.0"),
        ("^0.0.3", "1.0.0"),
    ] {
        assert_eq!(
            admission(required, runtime),
            Outside,
            "{required} {runtime}"
        );
    }
}

#[test]
fn a_declaration_that_is_no_caret_range_of_three_numbers_is_malformed() {
    for required in [
        "",
        "^",
        "0.1.0",
        "^0.1",
        "^0.1.0.0",
        "^a.b.c",
        "^0.1.x",
        "^-1.0.0",
        "^0..0",
        "^0.1.0 ",
        " ^0.1.0",
        ">=0.1.0",
        "~0.1.0",
        "^0.1.0-",
        "^0.1.0-.",
        "^0.1.0-rc..1",
        "^0.1.0-rc.",
        "^0.1.0-rc.1+build.5",
        "^0.1.0+build.5",
        "^0.1.0-rc_1",
        "^99999999999999999999.0.0",
    ] {
        assert_eq!(admission(required, "0.1.0"), MalformedRange, "{required:?}");
    }
}

#[test]
fn a_runtime_that_is_no_version_is_reported_as_such() {
    for runtime in ["", "0.1", "x.y.z", "0.1.0.0", "0.1.-1"] {
        assert_eq!(
            admission("^0.1.0", runtime),
            MalformedRuntime,
            "{runtime:?}"
        );
    }
}

#[test]
fn the_runtime_linked_is_in_the_range_every_stub_of_this_release_declares() {
    assert_eq!(
        admission(concat!("^", env!("CARGO_PKG_VERSION")), SDK_VERSION),
        Admitted
    );
}

#[test]
fn a_pre_release_is_below_the_release_it_precedes_so_it_is_outside_a_range_that_starts_there() {
    for (required, runtime) in [
        ("^0.1.0", "0.1.0-dev"),
        ("^0.2.0", "0.2.0-alpha.1"),
        ("^1.2.3", "1.2.3-rc.1"),
        ("^0.0.3", "0.0.3-rc.1"),
        ("^0.1.1", "0.1.1-dev+build.5"),
    ] {
        assert_eq!(
            admission(required, runtime),
            Outside,
            "{required} {runtime}"
        );
    }
}

#[test]
fn a_pre_release_of_the_next_line_or_of_a_later_release_is_outside_a_range_that_names_no_pre_release()
 {
    for (required, runtime) in [
        ("^0.1.0", "0.1.1-dev"),
        ("^0.1.0", "0.2.0-alpha.1"),
        ("^1.2.3", "2.0.0-rc.1"),
        ("^1.2.3", "1.3.0-rc.1"),
        ("^0.0.3", "0.0.4-alpha.1"),
    ] {
        assert_eq!(
            admission(required, runtime),
            Outside,
            "{required} {runtime}"
        );
    }
}

#[test]
fn a_range_that_names_a_pre_release_admits_it_and_what_follows_it_of_its_line() {
    for (required, runtime) in [
        ("^0.3.0-rc.1", "0.3.0-rc.1"),
        ("^0.3.0-rc.1", "0.3.0-rc.2"),
        ("^0.3.0-rc.1", "0.3.0-rc.10"),
        ("^0.3.0-rc.1", "0.3.0-rc.1.1"),
        ("^0.3.0-rc.1", "0.3.0-rc.1+build.5"),
        ("^0.3.0-rc.1", "0.3.0"),
        ("^0.3.0-rc.1", "0.3.9"),
        ("^1.0.0-beta.2", "1.0.0-beta.11"),
        ("^1.0.0-beta.2", "1.0.0-rc.1"),
        ("^1.0.0-beta.2", "1.0.0"),
        ("^1.0.0-1", "1.0.0-alpha"),
        ("^1.0.0-1", "1.0.0-2"),
    ] {
        assert_eq!(
            admission(required, runtime),
            Admitted,
            "{required} {runtime}"
        );
    }
}

#[test]
fn a_range_that_names_a_pre_release_excludes_the_pre_releases_below_it_and_those_of_other_releases()
{
    for (required, runtime) in [
        ("^0.3.0-rc.1", "0.3.0-alpha.1"),
        ("^0.3.0-rc.1", "0.3.0-rc"),
        ("^0.3.0-rc.1", "0.3.0-1"),
        ("^0.3.0-rc.1", "0.4.0-rc.1"),
        ("^0.3.0-rc.1", "0.3.1-rc.1"),
        ("^0.3.0-rc.1", "0.4.0"),
        ("^0.3.0-rc.1", "0.2.9"),
        ("^1.0.0-beta.2", "1.0.0-beta"),
        ("^1.0.0-beta.2", "1.0.0-beta.1"),
        ("^1.0.0-beta.2", "1.0.0-alpha.beta"),
        ("^1.0.0-beta.2", "2.0.0-beta.2"),
    ] {
        assert_eq!(
            admission(required, runtime),
            Outside,
            "{required} {runtime}"
        );
    }
}

#[test]
fn the_range_a_stub_derives_from_the_version_of_a_pre_release_workspace_admits_that_runtime() {
    for version in ["0.3.0-rc.1", "1.4.2-beta.7+build.9"] {
        let derived = format!("^{}", version.split('+').next().unwrap_or(version));
        assert_eq!(admission(&derived, version), Admitted, "{derived}");
    }
}

#[test]
fn a_release_at_the_upper_bound_is_outside_even_with_build_metadata() {
    for (required, runtime) in [
        ("^0.1.0", "0.2.0"),
        ("^0.1.0", "0.2.0+build.5"),
        ("^1.2.3", "2.0.0"),
        ("^0.0.3", "0.0.4"),
    ] {
        assert_eq!(
            admission(required, runtime),
            Outside,
            "{required} {runtime}"
        );
    }
}

#[test]
fn the_shared_vectors_every_runtime_checks_give_the_answers_of_this_one() {
    let vectors: serde_json::Value = serde_json::from_str(include_str!(
        "../../../sdks/conformance/vectors/runtime-range.json"
    ))
    .expect("the vectors are JSON");
    let cases = vectors["cases"].as_array().expect("the vectors have cases");
    assert_ne!(cases.len(), 0, "the vectors have no case");
    for case in cases {
        let required = case["required"].as_str().expect("a required range");
        let runtime = case["runtime"].as_str().expect("a runtime version");
        let expected = match case["expected"].as_str().expect("an expectation") {
            "admitted" => Admitted,
            "outside" => Outside,
            "malformed_range" => MalformedRange,
            "malformed_runtime" => MalformedRuntime,
            other => panic!("unknown expectation {other:?}"),
        };
        assert_eq!(
            admission(required, runtime),
            expected,
            "{required:?} {runtime:?}"
        );
    }
}
