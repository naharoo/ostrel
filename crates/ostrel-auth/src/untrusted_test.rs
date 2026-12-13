use super::*;

#[test]
fn a_short_plain_value_is_shown_quoted() {
    assert_eq!(
        Untrusted::new("https://idp.example").to_string(),
        "\"https://idp.example\""
    );
}

#[test]
fn a_line_break_a_terminal_escape_and_a_quote_are_shown_escaped() {
    let shown = Untrusted::new("a\nINFO forged line\r\u{1b}[31mred\"").to_string();

    assert_eq!(shown, r#""a\nINFO forged line\r\u{1b}[31mred\"""#);
    assert!(!shown.contains(['\n', '\r', '\u{1b}']));
}

#[test]
fn a_value_of_the_limit_is_shown_whole_and_a_longer_one_is_cut_and_marked() {
    let at_the_limit = "x".repeat(MAX_SHOWN_CHARACTERS);
    let over_it = "x".repeat(MAX_SHOWN_CHARACTERS + 1);

    assert_eq!(
        Untrusted::new(&at_the_limit).to_string(),
        format!("\"{at_the_limit}\"")
    );
    assert_eq!(
        Untrusted::new(&over_it).to_string(),
        format!("\"{at_the_limit}\"…")
    );
}

#[test]
fn the_limit_counts_characters_and_never_cuts_one_in_two() {
    let wide = "é".repeat(MAX_SHOWN_CHARACTERS + 5);

    let shown = Untrusted::new(&wide).to_string();

    assert_eq!(shown, format!("\"{}\"…", "é".repeat(MAX_SHOWN_CHARACTERS)));
}

#[test]
fn an_optional_value_keeps_the_debug_shape_of_an_option() {
    assert_eq!(
        format!("{:?}", Some("kid-1").map(Untrusted::new)),
        "Some(\"kid-1\")"
    );
}
