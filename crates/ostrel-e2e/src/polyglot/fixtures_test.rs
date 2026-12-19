use super::*;

const BUILT_CALLER: &str = "/build/rust-caller";
const BUILT_RESPONDER: &str = "/build/rust-responder";

fn rust() -> RustFixtures {
    RustFixtures {
        caller: BUILT_CALLER.into(),
        responder: BUILT_RESPONDER.into(),
    }
}

const ROOT: &str = "/repo";

fn variables(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
    entries
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

/// Every path of `files` is a file and nothing else is.
fn only(files: &'static [&'static str]) -> impl Fn(&Path) -> bool {
    move |path| files.iter().any(|file| Path::new(file) == path)
}

#[test]
fn a_variable_naming_a_file_locates_that_fixture() {
    const JAVA_CALLER: &str = "/built/java/caller";

    let fixtures = Fixtures::named_in(
        &variables(&[("OSTREL_POLYGLOT_JAVA_CALLER", JAVA_CALLER)]),
        &rust(),
        Path::new(ROOT),
        &only(&[JAVA_CALLER, BUILT_CALLER, BUILT_RESPONDER]),
    );

    assert_eq!(
        fixtures.located(Language::Java, Role::Caller),
        Some(&Located::At(JAVA_CALLER.into()))
    );
}

#[test]
fn a_variable_set_to_nothing_names_no_fixture_and_the_canonical_path_is_read_instead() {
    const BUILT: &str = "/repo/sdks/python/fixtures/responder";

    let fixtures = Fixtures::named_in(
        &variables(&[("OSTREL_POLYGLOT_PYTHON_RESPONDER", "")]),
        &rust(),
        Path::new(ROOT),
        &only(&[BUILT, BUILT_CALLER, BUILT_RESPONDER]),
    );

    assert_eq!(
        fixtures.located(Language::Python, Role::Responder),
        Some(&Located::At(BUILT.into()))
    );
}

#[test]
fn a_variable_naming_a_path_that_is_no_file_locates_that_path_as_no_file() {
    const GONE: &str = "/built/ts/caller";

    let fixtures = Fixtures::named_in(
        &variables(&[("OSTREL_POLYGLOT_TS_CALLER", GONE)]),
        &rust(),
        Path::new(ROOT),
        &only(&[BUILT_CALLER, BUILT_RESPONDER]),
    );

    assert_eq!(
        fixtures.located(Language::TypeScript, Role::Caller),
        Some(&Located::NotAFile(GONE.into()))
    );
}

#[test]
fn the_rust_fixtures_are_the_ones_built_beside_the_suite() {
    let fixtures = Fixtures::named_in(
        &variables(&[]),
        &rust(),
        Path::new(ROOT),
        &only(&[BUILT_CALLER, BUILT_RESPONDER]),
    );

    assert_eq!(
        fixtures.located(Language::Rust, Role::Caller),
        Some(&Located::At(BUILT_CALLER.into()))
    );
    assert_eq!(
        fixtures.located(Language::Rust, Role::Responder),
        Some(&Located::At(BUILT_RESPONDER.into()))
    );
}

#[test]
fn a_rust_fixture_the_build_did_not_leave_behind_is_located_as_no_file() {
    let fixtures = Fixtures::named_in(
        &variables(&[]),
        &rust(),
        Path::new(ROOT),
        &only(&[BUILT_RESPONDER]),
    );

    assert_eq!(
        fixtures.located(Language::Rust, Role::Caller),
        Some(&Located::NotAFile(BUILT_CALLER.into()))
    );
}

#[test]
fn a_variable_replaces_the_rust_fixture_built_beside_the_suite() {
    const STAMPED: &str = "/stamped/rust-caller";

    let fixtures = Fixtures::named_in(
        &variables(&[("OSTREL_POLYGLOT_RUST_CALLER", STAMPED)]),
        &rust(),
        Path::new(ROOT),
        &only(&[STAMPED, BUILT_CALLER, BUILT_RESPONDER]),
    );

    assert_eq!(
        fixtures.located(Language::Rust, Role::Caller),
        Some(&Located::At(STAMPED.into()))
    );
}

#[test]
fn a_demand_is_what_the_two_variables_of_the_machine_say() {
    assert!(!Demand::read(None, None).wanted());
    assert!(Demand::read(Some("true"), None).wanted());
    assert!(Demand::read(None, Some("1")).wanted());
    assert_eq!(
        Demand::read(Some("true"), None),
        Demand {
            continuous_integration: true,
            opted_in: false
        }
    );
    assert_eq!(
        Demand::read(None, Some("1")),
        Demand {
            continuous_integration: false,
            opted_in: true
        }
    );
}

#[test]
fn a_variable_set_to_nothing_asks_for_nothing() {
    assert_eq!(
        Demand::read(Some(""), Some("")),
        Demand {
            continuous_integration: false,
            opted_in: false
        }
    );
}

#[test]
fn the_opt_in_is_the_variable_the_testing_guide_names() {
    assert_eq!(OPT_IN_VARIABLE, "OSTREL_E2E_POLYGLOT");
}

#[test]
fn the_fixtures_of_a_port_are_looked_for_where_its_gate_builds_them() {
    assert_eq!(
        canonical_fixture_path(Path::new(ROOT), Language::Java, Role::Caller),
        Some(PathBuf::from("/repo/sdks/java/fixtures/caller"))
    );
    assert_eq!(
        canonical_fixture_path(Path::new(ROOT), Language::TypeScript, Role::Responder),
        Some(PathBuf::from("/repo/sdks/ts/fixtures/responder"))
    );
    assert_eq!(
        canonical_fixture_path(Path::new(ROOT), Language::Python, Role::Caller),
        Some(PathBuf::from("/repo/sdks/python/fixtures/caller"))
    );
}

#[test]
fn rust_has_no_canonical_path_because_it_has_no_sdk_tree() {
    for role in Role::ALL {
        assert_eq!(
            canonical_fixture_path(Path::new(ROOT), Language::Rust, role),
            None
        );
    }
}

#[test]
fn a_port_whose_gate_built_its_fixture_is_found_without_any_variable() {
    const BUILT: &str = "/repo/sdks/python/fixtures/responder";

    let fixtures = Fixtures::named_in(
        &variables(&[]),
        &rust(),
        Path::new(ROOT),
        &only(&[BUILT, BUILT_CALLER, BUILT_RESPONDER]),
    );

    assert_eq!(
        fixtures.located(Language::Python, Role::Responder),
        Some(&Located::At(BUILT.into()))
    );
}

#[test]
fn a_port_whose_gate_built_nothing_is_found_at_a_path_that_is_no_file() {
    let fixtures = Fixtures::named_in(
        &variables(&[]),
        &rust(),
        Path::new(ROOT),
        &only(&[BUILT_CALLER, BUILT_RESPONDER]),
    );

    assert_eq!(
        fixtures.located(Language::Java, Role::Caller),
        Some(&Located::NotAFile("/repo/sdks/java/fixtures/caller".into()))
    );
}

#[test]
fn the_root_of_the_repository_is_the_one_this_crate_is_in() {
    let root = repository_root();

    assert!(
        root.join("crates/ostrel-e2e/Cargo.toml").is_file(),
        "{} is no root of this repository",
        root.display()
    );
}
