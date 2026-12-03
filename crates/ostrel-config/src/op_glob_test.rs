use super::*;

fn glob(pattern: &str) -> OpGlob {
    pattern
        .parse()
        .unwrap_or_else(|error| panic!("`{pattern}` must parse: {error}"))
}

fn rejection(pattern: &str) -> OpGlobError {
    pattern
        .parse::<OpGlob>()
        .expect_err("glob must be rejected")
}

#[test]
fn parses_spec_examples() {
    for pattern in ["acme.*", "acme.orders.v1.*", "acme.reports.v1.Reports/*"] {
        assert_eq!(glob(pattern).as_str(), pattern);
    }
}

#[test]
fn parses_a_literal_op_id() {
    assert_eq!(
        glob("acme.orders.v1.Orders/Create").as_str(),
        "acme.orders.v1.Orders/Create"
    );
}

#[test]
fn parses_a_lone_wildcard() {
    assert_eq!(glob("*").as_str(), "*");
}

#[test]
fn rejects_empty_pattern() {
    assert_eq!(rejection(""), OpGlobError::Empty);
}

#[test]
fn rejects_characters_outside_op_ids_and_wildcard() {
    for (pattern, character) in [
        ("acme.?", '?'),
        ("acme.[ab]", '['),
        ("acme. orders", ' '),
        ("acme-orders.*", '-'),
        ("acmé.*", 'é'),
        ("acme.**/{a,b}", '{'),
    ] {
        assert_eq!(
            rejection(pattern),
            OpGlobError::InvalidCharacter { character },
            "{pattern}"
        );
    }
}

#[test]
fn rejects_more_than_one_slash() {
    assert_eq!(rejection("acme.v1.S/M/x"), OpGlobError::MultipleSlashes);
}

#[test]
fn rejects_adjacent_wildcards() {
    assert_eq!(rejection("acme.**"), OpGlobError::AdjacentWildcards);
}

#[test]
fn wildcard_matches_across_dots_and_the_slash() {
    let acme = glob("acme.*");
    assert!(acme.matches("acme.orders.v1.Orders/Create"));
    assert!(acme.matches("acme.reports.v1.Reports/Run"));
    assert!(!acme.matches("other.orders.v1.Orders/Create"));
    assert!(!acme.matches("acmeorders.v1.Orders/Create"));
}

#[test]
fn wildcard_matches_the_empty_string() {
    assert!(glob("acme.orders.v1.Orders/Create*").matches("acme.orders.v1.Orders/Create"));
}

#[test]
fn method_wildcard_matches_only_its_service() {
    let reports = glob("acme.reports.v1.Reports/*");
    assert!(reports.matches("acme.reports.v1.Reports/Run"));
    assert!(!reports.matches("acme.reports.v1.Exports/Run"));
}

#[test]
fn inner_wildcards_backtrack() {
    let pattern = glob("acme.*.v1.*/Get*");
    assert!(pattern.matches("acme.orders.v1.Orders/GetOrder"));
    assert!(pattern.matches("acme.a.v1.b.v1.C/Get"));
    assert!(!pattern.matches("acme.orders.v2.Orders/GetOrder"));
    assert!(!pattern.matches("acme.orders.v1.Orders/ListOrders"));
}

#[test]
fn literal_matches_only_itself_case_sensitively() {
    let create = glob("acme.orders.v1.Orders/Create");
    assert!(create.matches("acme.orders.v1.Orders/Create"));
    assert!(!create.matches("acme.orders.v1.Orders/create"));
    assert!(!create.matches("acme.orders.v1.Orders/CreateMany"));
}

#[test]
fn lone_wildcard_matches_every_op() {
    assert!(glob("*").matches("acme.orders.v1.Orders/Create"));
}

#[derive(Debug, PartialEq, serde::Deserialize)]
struct Globs {
    ops: Vec<OpGlob>,
}

#[test]
fn deserializes_globs_from_yaml_strings() {
    let globs: Globs =
        crate::yaml::from_yaml_str("ops: [\"acme.*\", acme.orders.v1.Orders/Create]\n")
            .expect("globs are valid");

    assert_eq!(
        globs,
        Globs {
            ops: vec![glob("acme.*"), glob("acme.orders.v1.Orders/Create")]
        }
    );
}

#[test]
fn invalid_glob_is_a_parse_error_at_its_entry() {
    let error = crate::yaml::from_yaml_str::<Globs>("ops:\n  - acme.*\n  - acme.**\n")
        .expect_err("second glob is invalid");

    assert_eq!(
        error.message(),
        "invalid value: string \"acme.**\", expected an op glob (`**` is not supported; a single `*` already matches across `.` and `/`)"
    );
    assert_eq!(
        error.location(),
        Some(crate::Location { line: 3, column: 5 })
    );
}

#[test]
fn empty_glob_is_a_parse_error() {
    let error = crate::yaml::from_yaml_str::<Globs>("ops: [\"\"]\n").expect_err("glob is empty");

    assert_eq!(
        error.message(),
        "invalid value: string \"\", expected an op glob (an op glob must not be empty)"
    );
}

#[test]
fn displays_as_written() {
    assert_eq!(glob("acme.*.v1.Orders/*").to_string(), "acme.*.v1.Orders/*");
}

#[test]
fn glob_without_wildcard_matches_only_the_same_op() {
    let exact = glob("acme.orders.v1.Orders/Create");
    assert!(exact.matches("acme.orders.v1.Orders/Create"));
    assert!(!exact.matches("acme.orders.v1.Orders/CreateMany"));
    assert!(!exact.matches("x.acme.orders.v1.Orders/Create"));
}

#[test]
fn literals_between_wildcards_match_in_order_without_overlapping_the_suffix() {
    let pattern = glob("a*bc*c");
    assert!(pattern.matches("abcc"));
    assert!(pattern.matches("axbcyc"));
    assert!(!pattern.matches("abc"));
    assert!(!pattern.matches("acbc"));
}
