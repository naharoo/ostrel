use super::*;

use serde_json::json;

#[test]
fn every_control_character_is_written_out_and_nothing_else_is_changed() {
    assert_eq!(
        safe("a\u{1b}[31mb\u{9b}2Jc\nd\re\tf\u{7f}g\u{85}h\u{0}i"),
        "a\\x1b[31mb\\x9b2Jc\\x0ad\\x0de\\x09f\\x7fg\\x85h\\x00i"
    );
    assert_eq!(safe("x\u{2028}y\u{2029}z"), "x\\u{2028}y\\u{2029}z");
    assert_eq!(safe("é 日本 ok-1.2/3 `x`"), "é 日本 ok-1.2/3 `x`");
}

#[test]
fn the_range_of_c1_controls_is_escaped_at_both_ends() {
    assert_eq!(safe("\u{80}\u{9f}\u{a0}"), "\\x80\\x9f\u{a0}");
    assert_eq!(safe("\u{1f}\u{20}"), "\\x1f ");
}

#[test]
fn a_bounded_text_is_cut_after_the_limit_and_says_so() {
    let long = "a".repeat(BODY_LIMIT + 1);
    let shown = bounded(&long);
    assert_eq!(
        shown,
        format!(
            "{}… (cut after {BODY_LIMIT} characters)",
            "a".repeat(BODY_LIMIT)
        )
    );
    assert_eq!(bounded(&"a".repeat(BODY_LIMIT)), "a".repeat(BODY_LIMIT));
}

#[test]
fn a_bounded_text_is_escaped_too() {
    assert_eq!(
        bounded("<html>\u{1b}[2J\u{9b}</html>"),
        "<html>\\x1b[2J\\x9b</html>"
    );
}

#[test]
fn json_text_escapes_del_c1_and_the_unicode_line_separators_inside_strings() {
    let value = json!({"k\u{7f}": "a\u{9b}b\u{85}c\u{2028}d\u{2029}e\u{1b}f"});
    assert_eq!(
        json_text(&value, false),
        "{\"k\\u007f\":\"a\\u009bb\\u0085c\\u2028d\\u2029e\\u001bf\"}"
    );
    assert_eq!(
        json_text(&value, true),
        "{\n  \"k\\u007f\": \"a\\u009bb\\u0085c\\u2028d\\u2029e\\u001bf\"\n}"
    );
}

#[test]
fn json_text_of_an_ordinary_value_is_what_serde_json_writes() {
    let value = json!({"a": [1, "é", null], "b": {"c": true}});
    assert_eq!(json_text(&value, false), value.to_string());
    assert_eq!(json_text(&value, true), format!("{value:#}"));
}
