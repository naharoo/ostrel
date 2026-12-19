use super::*;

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

const RUST_CALLER: &str = "/built/rust/caller";
const RUST_RESPONDER: &str = "/built/rust/responder";
const JAVA_CALLER: &str = "/built/java/caller";
const JAVA_RESPONDER: &str = "/built/java/responder";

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

/// The fixtures of Rust, both built.
fn rust_only() -> Fixtures {
    Fixtures::none()
        .with(Language::Rust, Role::Caller, RUST_CALLER)
        .with(Language::Rust, Role::Responder, RUST_RESPONDER)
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
fn a_ported_language_whose_caller_fixture_is_missing_fails() {
    let fixtures = Fixtures::none().with(Language::Rust, Role::Responder, RUST_RESPONDER);

    let planned = matrix(asked_for(), fixtures).plan(Language::Rust, Language::Rust);

    assert_eq!(
        planned.unwrap_err(),
        PlanError::MissingFixture {
            language: Language::Rust,
            role: Role::Caller,
            variable: "OSTREL_POLYGLOT_RUST_CALLER".to_owned(),
        }
    );
}

#[test]
fn a_ported_language_whose_responder_fixture_is_missing_fails() {
    let fixtures = Fixtures::none().with(Language::Rust, Role::Caller, RUST_CALLER);

    let planned = matrix(asked_for(), fixtures).plan(Language::Rust, Language::Rust);

    assert_eq!(
        planned.unwrap_err(),
        PlanError::MissingFixture {
            language: Language::Rust,
            role: Role::Responder,
            variable: "OSTREL_POLYGLOT_RUST_RESPONDER".to_owned(),
        }
    );
}

#[test]
fn the_failure_of_a_missing_fixture_says_which_variable_names_it() {
    let fixtures = Fixtures::none().with(Language::Rust, Role::Responder, RUST_RESPONDER);

    let planned = matrix(asked_for(), fixtures).plan(Language::Rust, Language::Rust);

    assert_eq!(
        planned.unwrap_err().to_string(),
        "the caller fixture of rust is missing: build it and name it in OSTREL_POLYGLOT_RUST_CALLER"
    );
}

#[test]
fn a_fixture_whose_path_is_no_file_fails() {
    let fixtures =
        rust_only().with_a_path_that_is_no_file(Language::Rust, Role::Caller, "/built/rust/gone");

    let planned = matrix(asked_for(), fixtures).plan(Language::Rust, Language::Rust);

    assert_eq!(
        planned.unwrap_err().to_string(),
        "the caller fixture of rust, named in OSTREL_POLYGLOT_RUST_CALLER, is no file: /built/rust/gone"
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
        "java is recorded as not yet in the matrix, but its caller fixture exists: /built/java/caller; delete its row from the register"
    );
}

#[test]
fn a_broken_fixture_is_reported_even_where_the_other_side_is_a_gap() {
    let fixtures = Fixtures::none().with(Language::Rust, Role::Caller, RUST_CALLER);

    let planned = matrix(asked_for(), fixtures).plan(Language::Java, Language::Rust);

    assert_eq!(
        planned.unwrap_err(),
        PlanError::MissingFixture {
            language: Language::Rust,
            role: Role::Responder,
            variable: "OSTREL_POLYGLOT_RUST_RESPONDER".to_owned(),
        }
    );
}

#[test]
fn a_machine_that_asked_for_nothing_skips_the_pair() {
    let planned = matrix(not_asked_for(), Fixtures::none()).plan(Language::Rust, Language::Rust);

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
        matrix(not_asked_for(), Fixtures::none()).plan(Language::Python, Language::Rust)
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
        matrix(opted_in, Fixtures::none())
            .plan(Language::Rust, Language::Rust)
            .unwrap_err(),
        PlanError::MissingFixture {
            language: Language::Rust,
            role: Role::Caller,
            variable: "OSTREL_POLYGLOT_RUST_CALLER".to_owned(),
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
