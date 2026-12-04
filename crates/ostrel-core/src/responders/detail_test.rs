use super::*;

/// A string of `bytes` ASCII letters, which is `bytes` bytes long.
fn letters(bytes: usize) -> String {
    "a".repeat(bytes)
}

#[test]
fn a_detail_within_the_limit_survives_unchanged() {
    assert_eq!(
        sanitized_detail("the order service refused the order"),
        "the order service refused the order"
    );
    assert_eq!(sanitized_detail(""), "");
}

#[test]
fn a_detail_of_exactly_the_limit_survives_whole() {
    let detail = letters(MAX_DETAIL_BYTES);

    let sanitized = sanitized_detail(&detail);

    assert_eq!(sanitized.len(), MAX_DETAIL_BYTES);
    assert_eq!(sanitized, detail);
}

#[test]
fn a_detail_one_byte_over_the_limit_is_cut_to_the_limit() {
    let sanitized = sanitized_detail(&letters(MAX_DETAIL_BYTES + 1));

    assert_eq!(sanitized, letters(MAX_DETAIL_BYTES));
}

#[test]
fn a_detail_is_never_cut_through_a_character() {
    // The last character of the limit's prefix is the three-byte `…`, so only its first two bytes fit.
    let detail = format!("{}…{}", letters(MAX_DETAIL_BYTES - 2), letters(8));

    let sanitized = sanitized_detail(&detail);

    assert_eq!(sanitized, letters(MAX_DETAIL_BYTES - 2));
}

#[test]
fn a_detail_is_cut_after_its_control_characters_are_removed() {
    let detail = format!("{}\n{}", letters(MAX_DETAIL_BYTES), letters(8));

    let sanitized = sanitized_detail(&detail);

    assert_eq!(sanitized, letters(MAX_DETAIL_BYTES));
}

#[test]
fn the_control_characters_of_a_detail_are_removed() {
    assert_eq!(
        sanitized_detail("Error: boom\n  at Orders.create(orders.rs:17)\r\n  at main\u{0}"),
        "Error: boom  at Orders.create(orders.rs:17)  at main"
    );
    assert_eq!(sanitized_detail("tab\there"), "tabhere");
    assert_eq!(sanitized_detail("escape\u{1b}[0m"), "escape[0m");
    assert_eq!(sanitized_detail("delete\u{7f}"), "delete");
    assert_eq!(sanitized_detail("next line\u{85}"), "next line");
}

#[test]
fn the_text_a_detail_carries_beyond_ascii_survives() {
    assert_eq!(
        sanitized_detail("la commande « A-1 » est refusée 🙁"),
        "la commande « A-1 » est refusée 🙁"
    );
}
