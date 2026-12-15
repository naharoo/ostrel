use super::*;

use serde_json::json;

#[test]
fn a_document_of_every_shape_is_written_as_block_yaml() {
    let value = json!({
        "items": [
            {"nodeId": "n1", "version": "0.1.0"},
            {"nodeId": "n2", "version": "0.1.0"},
        ],
        "hash": "sha256:ab",
        "empty": [],
        "none": {},
        "t": "true",
        "num": "123",
        "nested": {"x": [1, [2, 3]]},
    });

    assert_eq!(
        document(&value),
        "\
empty: []
hash: \"sha256:ab\"
items:
  - nodeId: n1
    version: \"0.1.0\"
  - nodeId: n2
    version: \"0.1.0\"
nested:
  x:
    - 1
    - - 2
      - 3
none: {}
num: \"123\"
t: \"true\"
"
    );
}

#[test]
fn a_scalar_document_is_one_line() {
    assert_eq!(document(&json!(7)), "7\n");
    assert_eq!(document(&json!(null)), "null\n");
    assert_eq!(document(&json!(false)), "false\n");
    assert_eq!(document(&json!("word")), "word\n");
}

#[test]
fn a_string_that_yaml_would_read_as_something_else_is_quoted() {
    for text in [
        "true", "False", "null", "yes", "No", "on", "OFF", "~", "", "1", "-1", ".5", "a b", "a: b",
        "#c", "x\ny", "q\"q",
    ] {
        let written = document(&json!({ "k": text }));

        assert_eq!(
            written,
            format!("k: {}\n", serde_json::to_string(text).expect("a string")),
            "{text:?}"
        );
    }
}

#[test]
fn a_string_of_letters_digits_and_dots_stays_plain() {
    assert_eq!(
        document(&json!({"op": "acme.orders.v1/Create", "k": "a_b-c"})),
        "k: a_b-c\nop: acme.orders.v1/Create\n"
    );
}

#[test]
fn a_key_that_needs_quoting_is_quoted() {
    assert_eq!(
        document(&json!({"a b": 1, "true": 2})),
        "\"a b\": 1\n\"true\": 2\n"
    );
}

#[test]
fn an_empty_list_of_items_is_a_scalar_document() {
    assert_eq!(document(&json!([])), "[]\n");
}

#[test]
fn a_list_of_scalars_is_a_block_sequence() {
    assert_eq!(document(&json!(["a", 1, null])), "- a\n- 1\n- null\n");
}

#[test]
fn a_string_with_del_a_c1_control_or_a_unicode_line_separator_is_quoted_with_escapes() {
    assert_eq!(
        document(&json!({"k": "a\u{7f}b\u{9b}c\u{85}d\u{2028}e\u{2029}f\u{1b}"})),
        "k: \"a\\u007fb\\u009bc\\u0085d\\u2028e\\u2029f\\u001b\"\n"
    );
    assert_eq!(
        document(&json!({"k\u{7f}": 1})),
        "\"k\\u007f\": 1\n"
    );
}

#[test]
fn what_is_written_parses_back_to_the_value_it_was_written_from() {
    let hostile = "a\u{1b}[31m\u{9b}2J\nb\u{7f}c\u{85}\u{2028}\u{2029}\td \"q\" \\ é 日本";
    let values = [
        json!({"items": [{"nodeId": "n1", "tenant": hostile}, {"nodeId": "n2", "tenant": "yes"}],
               "hash": "sha256:ab", "empty": [], "none": {}, "t": "true", "num": "123", "x": null}),
        json!([[1, 2], [{"a": {"c": 1}}], hostile, ""]),
        json!({hostile: [hostile, {"deep": [[hostile]]}]}),
        json!("a: b"),
        json!({"n": "0x1F", "f": "1e3", "tilde": "~", "dash": "- x", "hash": "#c"}),
    ];

    for value in values {
        let written = document(&value);
        let parsed: serde_json::Value =
            serde_saphyr::from_str(&written).unwrap_or_else(|error| panic!("{error}: {written}"));
        assert_eq!(parsed, value, "{written}");
    }
}
