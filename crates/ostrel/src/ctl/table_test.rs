use super::*;

use serde_json::json;

const NODES: &[Column] = &[
    Column::text("NODE", "nodeId"),
    Column::text("VERSION", "version"),
    Column::time("STARTED", "startedAtUnixUs"),
];

#[test]
fn rows_are_aligned_to_the_widest_cell_and_end_without_padding() {
    let items = vec![
        json!({"nodeId": "node-a", "version": "0.1.0", "startedAtUnixUs": 0}),
        json!({"nodeId": "b", "version": "0.1.0", "startedAtUnixUs": 1_700_000_000_000_000_i64}),
    ];

    assert_eq!(
        rows(NODES, &items),
        "\
NODE    VERSION  STARTED
node-a  0.1.0    1970-01-01T00:00:00Z
b       0.1.0    2023-11-14T22:13:20Z
"
    );
}

#[test]
fn no_items_is_the_header_alone() {
    assert_eq!(rows(NODES, &[]), "NODE  VERSION  STARTED\n");
}

#[test]
fn a_member_that_is_absent_or_null_is_a_dash() {
    let items = vec![json!({"nodeId": "a", "version": null})];

    assert_eq!(
        rows(NODES, &items),
        "NODE  VERSION  STARTED\na     -        -\n"
    );
}

#[test]
fn a_wider_header_than_every_cell_sets_the_width() {
    let items = vec![json!({"nodeId": "a", "version": "1", "startedAtUnixUs": 0})];

    assert!(rows(NODES, &items).starts_with("NODE  VERSION  STARTED\na     1        "));
}

#[test]
fn a_list_cell_joins_its_elements_with_commas_and_an_empty_one_is_a_dash() {
    let columns = [Column::list("OPS", "ops")];
    let items = vec![json!({"ops": ["a", "b"]}), json!({"ops": []})];

    assert_eq!(rows(&columns, &items), "OPS\na,b\n-\n");
}

#[test]
fn a_duration_cell_is_written_in_the_unit_suffixes_of_the_config() {
    let columns = [Column::duration("LEASE", "leaseTtlUs")];
    let items = vec![
        json!({"leaseTtlUs": 90_000_000}),
        json!({"leaseTtlUs": 0}),
        json!({"leaseTtlUs": 1_500_000}),
    ];

    assert_eq!(rows(&columns, &items), "LEASE\n1m30s\n0s\n1s500ms\n");
}

#[test]
fn numbers_booleans_and_nested_values_are_shown_as_their_json() {
    let columns = [
        Column::text("A", "a"),
        Column::text("B", "b"),
        Column::text("C", "c"),
    ];
    let items = vec![json!({"a": 3, "b": true, "c": {"x": 1}})];

    assert_eq!(rows(&columns, &items), "A  B     C\n3  true  {\"x\":1}\n");
}

#[test]
fn a_dotted_field_reaches_into_a_member() {
    let columns = [Column::text("CODE", "outcome.code")];
    let items = vec![json!({"outcome": {"code": "OK"}}), json!({})];

    assert_eq!(rows(&columns, &items), "CODE\nOK\n-\n");
}

#[test]
fn a_detail_lists_each_member_with_times_and_durations_in_words() {
    let value = json!({
        "callId": "c1",
        "admittedAtUnixUs": 0,
        "stopGraceUs": 5_000_000,
        "outcome": {"code": "OK"},
        "liveGroups": 2,
        "name": null,
    });

    assert_eq!(
        detail(&value),
        "\
admittedAtUnixUs  1970-01-01T00:00:00Z
callId            c1
liveGroups        2
name              -
outcome           {\"code\":\"OK\"}
stopGraceUs       5s
"
    );
}

#[test]
fn a_detail_of_something_that_is_not_an_object_is_its_json() {
    assert_eq!(detail(&json!([1, 2])), "[1,2]\n");
}

const HOSTILE: &str = "a\u{1b}[31m\u{9b}2J\nb\u{7f}c";
const HOSTILE_SHOWN: &str = "a\\x1b[31m\\x9b2J\\x0ab\\x7fc";

#[test]
fn a_text_cell_never_carries_a_control_character_or_a_line_break() {
    let columns = [Column::text("TENANT", "tenant"), Column::text("N", "n")];
    let items = vec![json!({"tenant": HOSTILE, "n": 1})];

    assert_eq!(
        rows(&columns, &items),
        format!(
            "TENANT{}  N\n{HOSTILE_SHOWN}  1\n",
            " ".repeat(HOSTILE_SHOWN.len() - 6)
        )
    );
}

#[test]
fn a_list_cell_and_a_time_cell_that_falls_back_to_its_text_are_escaped() {
    let columns = [Column::list("OPS", "ops"), Column::time("AT", "at")];
    let items = vec![json!({"ops": [HOSTILE, "b"], "at": HOSTILE})];

    assert_eq!(
        rows(&columns, &items),
        format!(
            "OPS{}  AT\n{HOSTILE_SHOWN},b  {HOSTILE_SHOWN}\n",
            " ".repeat(HOSTILE_SHOWN.len() + 2 - 3)
        )
    );
}

#[test]
fn a_nested_value_shown_as_json_escapes_del_and_c1() {
    let columns = [Column::text("C", "c")];
    let items = vec![json!({"c": {"k": "x\u{7f}y\u{9b}"}})];

    assert_eq!(rows(&columns, &items), "C\n{\"k\":\"x\\u007fy\\u009b\"}\n");
}

#[test]
fn a_detail_escapes_the_names_and_the_values() {
    let value = json!({HOSTILE: HOSTILE});

    assert_eq!(
        detail(&value),
        format!("{HOSTILE_SHOWN}  {HOSTILE_SHOWN}\n")
    );
}

#[test]
fn a_detail_of_something_that_is_not_an_object_escapes_del_and_c1() {
    assert_eq!(detail(&json!(["\u{7f}\u{9b}"])), "[\"\\u007f\\u009b\"]\n");
}
