//! What may be printed of text a control plane or an issuer sent: nothing in it acts as a control sequence.

use serde_json::Value;

/// How many characters of an answer that is no JSON an error shows.
pub(crate) const BODY_LIMIT: usize = 512;

fn is_unprintable(character: char) -> bool {
    character.is_control() || matches!(character, '\u{2028}' | '\u{2029}')
}

/// `text` with every C0 control, DEL, C1 control, line break and U+2028 or U+2029 written out (`\x1b`,
/// `\u{2028}`), so a terminal shows it and does not act on it.
pub(crate) fn safe(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for character in text.chars() {
        if !is_unprintable(character) {
            shown.push(character);
        } else if u32::from(character) < 0x100 {
            let code = format!("\\x{:02x}", u32::from(character));
            shown.push_str(&code);
        } else {
            let code = format!("\\u{{{:04x}}}", u32::from(character));
            shown.push_str(&code);
        }
    }
    shown
}

/// [`safe`] of the first [`BODY_LIMIT`] characters of `text`, and a note where it was cut.
pub(crate) fn bounded(text: &str) -> String {
    match text.char_indices().nth(BODY_LIMIT) {
        None => safe(text),
        Some((cut, _)) => format!(
            "{}… (cut after {BODY_LIMIT} characters)",
            safe(text.get(..cut).unwrap_or_default())
        ),
    }
}

/// `serialized` JSON with DEL, C1 controls and U+2028 and U+2029 written as `\uNNNN`. In serialized JSON they
/// can only stand inside a string, so the text stays the same JSON.
pub(crate) fn escape_json_extras(serialized: &str) -> String {
    let mut shown = String::with_capacity(serialized.len());
    for character in serialized.chars() {
        if matches!(character, '\u{7f}'..='\u{9f}' | '\u{2028}' | '\u{2029}') {
            let code = format!("\\u{:04x}", u32::from(character));
            shown.push_str(&code);
        } else {
            shown.push(character);
        }
    }
    shown
}

/// `value` as JSON, compact or pretty-printed, that is safe to print.
pub(crate) fn json_text(value: &Value, pretty: bool) -> String {
    let serialized = if pretty {
        format!("{value:#}")
    } else {
        value.to_string()
    };
    escape_json_extras(&serialized)
}

#[cfg(test)]
#[path = "terminal_test.rs"]
mod terminal_test;
