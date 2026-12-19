use super::*;

use std::path::Path;

use crate::polyglot::fixtures::RustFixtures;

const JAVA_IS_LATE: &str =
    "the Java SDK is built by a work package of its own and ships no fixture";
const PYTHON_IS_LATE: &str =
    "the Python SDK is built by a work package of its own and ships no fixture";
const TS_IS_LATE: &str =
    "the TypeScript SDK is built by a work package of its own and ships no fixture";
const REGISTER: Register = Register::of(&[
    (Language::Java, JAVA_IS_LATE),
    (Language::TypeScript, TS_IS_LATE),
    (Language::Python, PYTHON_IS_LATE),
]);

const ROOT: &str = "/repo";
const RUST_CALLER: &str = "/built/rust/caller";
const RUST_RESPONDER: &str = "/built/rust/responder";
const JAVA_CALLER: &str = "/repo/sdks/java/fixtures/caller";
const JAVA_RESPONDER: &str = "/repo/sdks/java/fixtures/responder";

fn asked_for() -> Demand {
    Demand {
        continuous_integration: true,
        opted_in: false,
    }
}

fn not_asked_for() -> Demand {
    Demand {
        continuous_integration: false,
        opted_in: false,
    }
}

/// Nothing is built but the two fixtures of Rust, as in a repository where no port has landed.
fn rust_only() -> Fixtures {
    nothing_built()
        .with(Language::Rust, Role::Caller, RUST_CALLER)
        .with(Language::Rust, Role::Responder, RUST_RESPONDER)
}

fn nothing_built() -> Fixtures {
    Fixtures::nothing_built(
        Path::new(ROOT),
        &RustFixtures {
            caller: RUST_CALLER.into(),
            responder: RUST_RESPONDER.into(),
        },
    )
}

fn matrix(demand: Demand, fixtures: Fixtures) -> Matrix {
    Matrix::new(demand, fixtures, REGISTER)
}

#[test]
fn a_pair_of_two_ported_languages_with_both_fixtures_runs() {
    let planned = matrix(asked_for(), rust_only()).plan(Language::Rust, Language::Rust);

    assert_eq!(
        planned,
        Ok(Plan::Run(Participants {
            caller: Language::Rust,
            responder: Language::Rust,
            caller_fixture: RUST_CALLER.into(),
            responder_fixture: RUST_RESPONDER.into(),
        }))
    );
}

#[test]
fn a_ported_language_whose_caller_fixture_is_not_built_fails() {
    let fixtures = nothing_built().with(Language::Rust, Role::Responder, RUST_RESPONDER);

    let planned = matrix(asked_for(), fixtures).plan(Language::Rust, Language::Rust);

    assert_eq!(
        planned.unwrap_err(),
        PlanError::NoSuchFixture {
            language: Language::Rust,
            role: Role::Caller,
            variable: "OSTREL_POLYGLOT_RUST_CALLER".to_owned(),
            path: RUST_CALLER.into(),
        }
    );
}

#[test]
fn a_ported_language_whose_responder_fixture_is_not_built_fails() {
    let fixtures = nothing_built().with(Language::Rust, Role::Caller, RUST_CALLER);

    let planned = matrix(asked_for(), fixtures).plan(Language::Rust, Language::Rust);

    assert_eq!(
        planned.unwrap_err(),
        PlanError::NoSuchFixture {
            language: Language::Rust,
            role: Role::Responder,
            variable: "OSTREL_POLYGLOT_RUST_RESPONDER".to_owned(),
            path: RUST_RESPONDER.into(),
        }
    );
}

#[test]
fn the_failure_of_a_fixture_that_is_not_built_says_the_path_and_the_variable() {
    let fixtures = nothing_built().with(Language::Rust, Role::Responder, RUST_RESPONDER);

    let planned = matrix(asked_for(), fixtures).plan(Language::Rust, Language::Rust);

    assert_eq!(
        planned.unwrap_err().to_string(),
        "the caller fixture of rust is not built: /built/rust/caller is no file; build it there or name another in OSTREL_POLYGLOT_RUST_CALLER"
    );
}

/// The failure a port that has landed and built nothing gets: the matrix names the path its gate builds at.
#[test]
fn a_port_that_is_no_gap_and_has_built_nothing_fails_naming_the_path_of_its_gate() {
    const REGISTER_WITHOUT_JAVA: Register = Register::of(&[
        (Language::TypeScript, TS_IS_LATE),
        (Language::Python, PYTHON_IS_LATE),
    ]);

    let planned = Matrix::new(asked_for(), rust_only(), REGISTER_WITHOUT_JAVA)
        .plan(Language::Rust, Language::Java);

    assert_eq!(
        planned.unwrap_err(),
        PlanError::NoSuchFixture {
            language: Language::Java,
            role: Role::Responder,
            variable: "OSTREL_POLYGLOT_JAVA_RESPONDER".to_owned(),
            path: JAVA_RESPONDER.into(),
        }
    );
}

#[test]
fn a_pair_whose_caller_is_not_yet_ported_is_reported_as_a_gap() {
    let planned = matrix(asked_for(), rust_only()).plan(Language::Java, Language::Rust);

    assert_eq!(
        planned,
        Ok(Plan::NotYetPorted(Gap {
            caller: Language::Java,
            responder: Language::Rust,
            missing: vec![(Language::Java, JAVA_IS_LATE)],
        }))
    );
}

#[test]
fn a_pair_of_two_languages_that_are_not_yet_ported_names_both() {
    let planned = matrix(asked_for(), rust_only()).plan(Language::Java, Language::Python);

    assert_eq!(
        planned,
        Ok(Plan::NotYetPorted(Gap {
            caller: Language::Java,
            responder: Language::Python,
            missing: vec![
                (Language::Java, JAVA_IS_LATE),
                (Language::Python, PYTHON_IS_LATE)
            ],
        }))
    );
}

#[test]
fn a_pair_of_one_language_that_is_not_yet_ported_names_it_once() {
    let planned = matrix(asked_for(), rust_only()).plan(Language::Java, Language::Java);

    assert_eq!(
        planned,
        Ok(Plan::NotYetPorted(Gap {
            caller: Language::Java,
            responder: Language::Java,
            missing: vec![(Language::Java, JAVA_IS_LATE)],
        }))
    );
}

#[test]
fn the_gap_says_the_pair_and_why_each_side_is_missing() {
    let Ok(Plan::NotYetPorted(gap)) =
        matrix(asked_for(), rust_only()).plan(Language::Java, Language::Python)
    else {
        panic!("a pair of two unported languages is a gap");
    };

    assert_eq!(
        gap.to_string(),
        format!(
            "java -> python: not yet in the matrix: java: {JAVA_IS_LATE}; python: {PYTHON_IS_LATE}"
        )
    );
}

#[test]
fn a_language_recorded_as_a_gap_whose_fixture_exists_fails_as_stale() {
    let fixtures = rust_only().with(Language::Java, Role::Responder, JAVA_RESPONDER);

    let planned = matrix(asked_for(), fixtures).plan(Language::Rust, Language::Java);

    assert_eq!(
        planned.unwrap_err(),
        PlanError::StaleGap {
            language: Language::Java,
            role: Role::Responder,
            path: JAVA_RESPONDER.into(),
        }
    );
}

#[test]
fn the_failure_of_a_stale_gap_asks_for_the_row_to_be_deleted() {
    let fixtures = rust_only().with(Language::Java, Role::Caller, JAVA_CALLER);

    let planned = matrix(asked_for(), fixtures).plan(Language::Java, Language::Rust);

    assert_eq!(
        planned.unwrap_err().to_string(),
        format!(
            "java is recorded as not yet in the matrix, but its caller fixture exists: {JAVA_CALLER}; delete its row from the register"
        )
    );
}

#[test]
fn a_broken_fixture_is_reported_even_where_the_other_side_is_a_gap() {
    let fixtures = nothing_built().with(Language::Rust, Role::Caller, RUST_CALLER);

    let planned = matrix(asked_for(), fixtures).plan(Language::Java, Language::Rust);

    assert_eq!(
        planned.unwrap_err(),
        PlanError::NoSuchFixture {
            language: Language::Rust,
            role: Role::Responder,
            variable: "OSTREL_POLYGLOT_RUST_RESPONDER".to_owned(),
            path: RUST_RESPONDER.into(),
        }
    );
}

#[test]
fn a_machine_that_asked_for_nothing_skips_the_pair() {
    let planned = matrix(not_asked_for(), nothing_built()).plan(Language::Rust, Language::Rust);

    assert_eq!(
        planned,
        Ok(Plan::Skipped(Skip {
            caller: Language::Rust,
            responder: Language::Rust,
        }))
    );
}

#[test]
fn a_machine_that_asked_for_nothing_skips_a_pair_that_is_not_yet_ported_too() {
    let planned = matrix(not_asked_for(), rust_only()).plan(Language::Java, Language::Rust);

    assert_eq!(
        planned,
        Ok(Plan::Skipped(Skip {
            caller: Language::Java,
            responder: Language::Rust,
        }))
    );
}

#[test]
fn the_skip_says_which_variable_turns_the_matrix_on() {
    let Ok(Plan::Skipped(skip)) =
        matrix(not_asked_for(), nothing_built()).plan(Language::Python, Language::Rust)
    else {
        panic!("a machine that asked for nothing skips");
    };

    assert_eq!(
        skip.to_string(),
        "python -> rust: skipped, set OSTREL_E2E_POLYGLOT=1 to run the cross-language matrix"
    );
}

#[test]
fn a_machine_that_opted_in_runs_the_pair_and_fails_on_a_missing_fixture() {
    let opted_in = Demand {
        continuous_integration: false,
        opted_in: true,
    };

    assert_eq!(
        matrix(opted_in, rust_only()).plan(Language::Rust, Language::Rust),
        Ok(Plan::Run(Participants {
            caller: Language::Rust,
            responder: Language::Rust,
            caller_fixture: RUST_CALLER.into(),
            responder_fixture: RUST_RESPONDER.into(),
        }))
    );
    assert_eq!(
        matrix(opted_in, nothing_built())
            .plan(Language::Rust, Language::Rust)
            .unwrap_err(),
        PlanError::NoSuchFixture {
            language: Language::Rust,
            role: Role::Caller,
            variable: "OSTREL_POLYGLOT_RUST_CALLER".to_owned(),
            path: RUST_CALLER.into(),
        }
    );
}

#[test]
fn every_pair_of_the_matrix_is_planned_and_none_is_lost() {
    let matrix = matrix(asked_for(), rust_only());
    let mut planned = 0;
    let mut ran = 0;
    for caller in Language::ALL {
        for responder in Language::ALL {
            planned += 1;
            match matrix.plan(caller, responder) {
                Ok(Plan::Run(_participants)) => ran += 1,
                Ok(Plan::NotYetPorted(_gap)) => {}
                Ok(Plan::Skipped(_skip)) => panic!("{caller} -> {responder} was asked for"),
                Err(failure) => panic!("{caller} -> {responder}: {failure}"),
            }
        }
    }

    assert_eq!(planned, 16);
    assert_eq!(ran, 1, "only the one ported language pairs up");
}
