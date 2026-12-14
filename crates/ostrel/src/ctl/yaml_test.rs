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
