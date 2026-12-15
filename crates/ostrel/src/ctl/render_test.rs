use super::*;

use serde_json::json;

use crate::ctl::args::Output;
use crate::ctl::table::Column;

const NODES: &[Column] = &[Column::text("NODE", "nodeId")];

fn items() -> Value {
    json!([{"nodeId": "a"}, {"nodeId": "b"}])
}

#[test]
fn json_is_the_answer_pretty_printed_whatever_the_layout() {
    let expected = "[\n  {\n    \"nodeId\": \"a\"\n  },\n  {\n    \"nodeId\": \"b\"\n  }\n]\n";

    assert_eq!(
        render(Output::Json, &Layout::Rows(NODES), &items()),
        expected
    );
    assert_eq!(render(Output::Json, &Layout::Detail, &items()), expected);
    assert_eq!(render(Output::Json, &Layout::Document, &items()), expected);
}

#[test]
fn yaml_is_the_same_document_whatever_the_layout() {
    let expected = "- nodeId: a\n- nodeId: b\n";

    assert_eq!(
        render(Output::Yaml, &Layout::Rows(NODES), &items()),
        expected
    );
    assert_eq!(render(Output::Yaml, &Layout::Document, &items()), expected);
}

#[test]
fn a_table_of_rows_has_a_column_per_definition() {
    assert_eq!(
        render(Output::Table, &Layout::Rows(NODES), &items()),
        "NODE\na\nb\n"
    );
}

#[test]
fn a_table_of_a_detail_lists_its_members() {
    assert_eq!(
        render(Output::Table, &Layout::Detail, &json!({"a": 1})),
        "a  1\n"
    );
}

#[test]
fn a_table_of_a_document_is_the_document_as_it_was_served() {
    assert_eq!(
        render(
            Output::Table,
            &Layout::Document,
            &json!({"config": {"b": 1, "a": [1]}, "hash": "h"})
        ),
        "{\"config\":{\"a\":[1],\"b\":1},\"hash\":\"h\"}\n"
    );
}

#[test]
fn json_and_a_document_escape_del_c1_and_the_unicode_line_separators() {
    let value = json!({"a": "x\u{7f}\u{9b}\u{2028}"});
    let expected_pretty = "{\n  \"a\": \"x\\u007f\\u009b\\u2028\"\n}\n";

    assert_eq!(
        render(Output::Json, &Layout::Document, &value),
        expected_pretty
    );
    assert_eq!(
        render(Output::Table, &Layout::Document, &value),
        "{\"a\":\"x\\u007f\\u009b\\u2028\"}\n"
    );
}

#[test]
fn rows_and_detail_of_the_table_output_escape_what_the_server_sent() {
    let value = json!([{"nodeId": "a\u{1b}[2J"}]);

    assert_eq!(
        render(Output::Table, &Layout::Rows(NODES), &value),
        "NODE\na\\x1b[2J\n"
    );
    assert_eq!(
        render(
            Output::Table,
            &Layout::Detail,
            &json!({"nodeId": "a\u{9b}"})
        ),
        "nodeId  a\\x9b\n"
    );
}
