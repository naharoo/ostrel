use super::*;

const VALID: &str = r#"
[layers.domain]
description = "Gateway logic"
forbidden_external = ["tonic", "aws-*"]

[layers.adapter]
description = "Storage technologies"

[crates.ostrel-backend]
layer = "domain"

[crates.ostrel-core]
layer = "domain"
may_depend_on = ["ostrel-backend"]
dev_may_depend_on = ["ostrel-backend-memory"]
forbidden_external = ["redis"]
allowed_external_exceptions = ["aws-config"]

[crates.ostrel-backend-memory]
layer = "adapter"
may_depend_on = ["ostrel-backend"]
"#;

fn name(text: &str) -> CrateName {
    CrateName::from(text)
}

fn core_rules(rules: &Rules) -> &CrateRules {
    rules.crate_rules(&name("ostrel-core")).unwrap()
}

#[test]
fn lists_every_crate_in_the_file() {
    let rules = Rules::parse(VALID).unwrap();

    let names: Vec<&str> = rules.crate_names().map(CrateName::as_str).collect();
    assert_eq!(
        names,
        ["ostrel-backend", "ostrel-backend-memory", "ostrel-core"]
    );
}

#[test]
fn normal_and_build_edges_need_may_depend_on() {
    let rules = Rules::parse(VALID).unwrap();
    let core = core_rules(&rules);

    assert!(core.allows_internal(&name("ostrel-backend"), DependencyKind::Normal));
    assert!(core.allows_internal(&name("ostrel-backend"), DependencyKind::Build));
    assert!(!core.allows_internal(&name("ostrel-backend-memory"), DependencyKind::Normal));
    assert!(!core.allows_internal(&name("ostrel-backend-memory"), DependencyKind::Build));
}

#[test]
fn dev_edges_accept_either_list() {
    let rules = Rules::parse(VALID).unwrap();
    let core = core_rules(&rules);

    assert!(core.allows_internal(&name("ostrel-backend"), DependencyKind::Dev));
    assert!(core.allows_internal(&name("ostrel-backend-memory"), DependencyKind::Dev));
    assert!(!core.allows_internal(&name("ostrel-core"), DependencyKind::Dev));
}

#[test]
fn crate_forbidden_external_extends_the_layer_list() {
    let rules = Rules::parse(VALID).unwrap();
    let core = core_rules(&rules);

    assert_eq!(
        core.forbidding_glob(&name("tonic"))
            .map(Glob::to_string)
            .as_deref(),
        Some("tonic")
    );
    assert_eq!(
        core.forbidding_glob(&name("redis"))
            .map(Glob::to_string)
            .as_deref(),
        Some("redis")
    );
    assert_eq!(
        core.forbidding_glob(&name("aws-sdk-s3"))
            .map(Glob::to_string)
            .as_deref(),
        Some("aws-*")
    );
    assert_eq!(core.forbidding_glob(&name("serde")), None);
}

#[test]
fn exceptions_lift_a_forbidden_external() {
    let rules = Rules::parse(VALID).unwrap();

    assert_eq!(
        core_rules(&rules).forbidding_glob(&name("aws-config")),
        None
    );
}

#[test]
fn crate_without_forbidden_external_inherits_its_layer_list_only() {
    let rules = Rules::parse(VALID).unwrap();
    let backend = rules.crate_rules(&name("ostrel-backend")).unwrap();

    assert_eq!(
        backend
            .forbidding_glob(&name("tonic"))
            .map(Glob::to_string)
            .as_deref(),
        Some("tonic")
    );
    assert_eq!(backend.forbidding_glob(&name("redis")), None);
}

/// The TOML error a parse error carries as its source; `None` for any other error.
fn toml_source(error: &RulesError) -> Option<String> {
    error
        .source()
        .and_then(|source| source.downcast_ref::<toml::de::Error>())
        .map(ToString::to_string)
}

#[test]
fn parse_error_leaves_the_toml_detail_to_its_source() {
    let error = Rules::parse("[crates.ostrel-core\nlayer = ").unwrap_err();

    assert_eq!(error.to_string(), "malformed dependency rules");
}

#[test]
fn invalid_toml_is_a_parse_error() {
    let error = Rules::parse("[crates.ostrel-core\nlayer = ").unwrap_err();

    assert_eq!(
        toml_source(&error).as_deref(),
        Some(
            "TOML parse error at line 1, column 20\n  |\n1 | [crates.ostrel-core\n  |                    ^\nunclosed table, expected `]`\n"
        )
    );
}

#[test]
fn missing_layer_field_is_a_parse_error_naming_the_field() {
    let text = "[layers.domain]\ndescription = \"d\"\n\n[crates.ostrel-core]\nmay_depend_on = []\n";

    let error = Rules::parse(text).unwrap_err();

    assert_eq!(
        toml_source(&error).as_deref(),
        Some(
            "TOML parse error at line 4, column 1\n  |\n4 | [crates.ostrel-core]\n  | ^^^^^^^^^^^^^^^^^^^^\nmissing field `layer`\n"
        )
    );
}

#[test]
fn misspelled_field_is_a_parse_error_naming_the_field() {
    let text = "[layers.domain]\ndescription = \"d\"\n\n[crates.ostrel-core]\nlayer = \"domain\"\nmay_depends_on = []\n";

    let error = Rules::parse(text).unwrap_err();

    assert_eq!(
        toml_source(&error).as_deref(),
        Some(
            "TOML parse error at line 6, column 1\n  |\n6 | may_depends_on = []\n  | ^^^^^^^^^^^^^^\nunknown field `may_depends_on`, expected one of `layer`, `may_depend_on`, `dev_may_depend_on`, `forbidden_external`, `allowed_external_exceptions`\n"
        )
    );
}

#[test]
fn file_without_crates_table_is_a_parse_error() {
    let error = Rules::parse("[layers.domain]\ndescription = \"d\"\n").unwrap_err();

    assert_eq!(
        toml_source(&error).as_deref(),
        Some(
            "TOML parse error at line 1, column 1\n  |\n1 | [layers.domain]\n  | ^\nmissing field `crates`\n"
        )
    );
}

#[test]
fn validation_errors_have_no_source() {
    let empty_description = "[layers.domain]\ndescription = \"\"\n\n[crates]\n";
    let unknown_layer =
        "[layers.domain]\ndescription = \"d\"\n\n[crates.ostrel-core]\nlayer = \"domian\"\n";
    let unknown_crate = "[layers.domain]\ndescription = \"d\"\n\n[crates.ostrel-core]\nlayer = \"domain\"\nmay_depend_on = [\"ostrel-bakend\"]\n";

    for text in [empty_description, unknown_layer, unknown_crate] {
        let error = Rules::parse(text).unwrap_err();

        assert!(error.source().is_none(), "{error:?}");
    }
}

#[test]
fn empty_layer_description_is_rejected() {
    let text = "[layers.domain]\ndescription = \"  \"\n\n[crates]\n";

    let error = Rules::parse(text).unwrap_err();

    assert_eq!(
        error.to_string(),
        "layer domain needs a non-empty description"
    );
}

#[test]
fn unknown_layer_reference_is_rejected() {
    let text = "[layers.domain]\ndescription = \"d\"\n\n[crates.ostrel-core]\nlayer = \"domian\"\n";

    let error = Rules::parse(text).unwrap_err();

    assert_eq!(
        error.to_string(),
        "crate ostrel-core refers to unknown layer domian"
    );
}

#[test]
fn may_depend_on_an_unlisted_crate_is_rejected() {
    let text = "[layers.domain]\ndescription = \"d\"\n\n[crates.ostrel-core]\nlayer = \"domain\"\nmay_depend_on = [\"ostrel-bakend\"]\n";

    let error = Rules::parse(text).unwrap_err();

    assert_eq!(
        error.to_string(),
        "crate ostrel-core lists ostrel-bakend in may_depend_on, but ostrel-bakend has no [crates.ostrel-bakend] entry"
    );
}

#[test]
fn dev_may_depend_on_an_unlisted_crate_is_rejected() {
    let text = "[layers.domain]\ndescription = \"d\"\n\n[crates.ostrel-core]\nlayer = \"domain\"\ndev_may_depend_on = [\"ostrel-testkit\"]\n";

    let error = Rules::parse(text).unwrap_err();

    assert_eq!(
        error.to_string(),
        "crate ostrel-core lists ostrel-testkit in dev_may_depend_on, but ostrel-testkit has no [crates.ostrel-testkit] entry"
    );
}

#[test]
fn the_repository_rules_file_is_valid() {
    let text = include_str!("../../docs/architecture/dependency-rules.toml");

    let rules = Rules::parse(text).unwrap();

    assert!(rules.crate_rules(&name("ostrel-core")).is_some());
}
