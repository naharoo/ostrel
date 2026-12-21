use super::*;

#[test]
fn every_language_of_the_matrix_is_listed_once() {
    let mut listed = Language::ALL.to_vec();
    listed.sort_unstable();
    listed.dedup();

    assert_eq!(listed, Language::ALL.to_vec());
    assert_eq!(
        Language::ALL,
        [
            Language::Rust,
            Language::Java,
            Language::TypeScript,
            Language::Python
        ]
    );
}

#[test]
fn the_sdk_name_of_each_language_is_the_one_that_languages_sdk_sends() {
    assert_eq!(Language::Rust.sdk_name(), ostrel_sdk::SDK_NAME);
    assert_eq!(Language::Java.sdk_name(), "ostrel-java");
    assert_eq!(Language::TypeScript.sdk_name(), "ostrel-ts");
    assert_eq!(Language::Python.sdk_name(), "ostrel-python");
}

#[test]
fn no_two_languages_share_an_sdk_name() {
    let mut names: Vec<&str> = Language::ALL.iter().map(|it| it.sdk_name()).collect();
    let total = names.len();
    names.sort_unstable();
    names.dedup();

    assert_eq!(names.len(), total, "{names:?}");
}

#[test]
fn a_language_is_written_as_its_slug() {
    assert_eq!(Language::Rust.to_string(), "rust");
    assert_eq!(Language::Java.to_string(), "java");
    assert_eq!(Language::TypeScript.to_string(), "ts");
    assert_eq!(Language::Python.to_string(), "python");
}

#[test]
fn a_sentence_names_a_language_as_people_write_it() {
    assert_eq!(Language::Rust.name(), "Rust");
    assert_eq!(Language::Java.name(), "Java");
    assert_eq!(Language::TypeScript.name(), "TypeScript");
    assert_eq!(Language::Python.name(), "Python");
}

#[test]
fn a_role_is_written_as_its_slug() {
    assert_eq!(Role::Caller.to_string(), "caller");
    assert_eq!(Role::Responder.to_string(), "responder");
    assert_eq!(Role::ALL, [Role::Caller, Role::Responder]);
}

#[test]
fn the_fixture_variable_names_the_language_and_the_role() {
    assert_eq!(
        fixture_variable(Language::TypeScript, Role::Caller),
        "OSTREL_POLYGLOT_TS_CALLER"
    );
    assert_eq!(
        fixture_variable(Language::Python, Role::Responder),
        "OSTREL_POLYGLOT_PYTHON_RESPONDER"
    );
    assert_eq!(
        fixture_variable(Language::Rust, Role::Caller),
        "OSTREL_POLYGLOT_RUST_CALLER"
    );
}

#[test]
fn no_two_participants_share_a_fixture_variable() {
    let mut variables: Vec<String> = Language::ALL
        .iter()
        .flat_map(|language| {
            Role::ALL
                .iter()
                .map(move |role| fixture_variable(*language, *role))
        })
        .collect();
    let total = variables.len();
    variables.sort_unstable();
    variables.dedup();

    assert_eq!(variables.len(), total, "{variables:?}");
    assert_eq!(total, 8);
}
