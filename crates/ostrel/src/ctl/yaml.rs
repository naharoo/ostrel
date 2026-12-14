//! The YAML the `yaml` output prints: block style, from a JSON value.

use serde_json::Value;

/// `value` as a YAML document of block collections.
pub(crate) fn document(value: &Value) -> String {
    let mut out = String::new();
    match scalar(value) {
        Some(text) => {
            out.push_str(&text);
            out.push('\n');
        }
        None => block(value, 0, &mut out),
    }
    out
}

/// The one-line text of a value that is not a non-empty collection.
fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::Null => Some("null".to_owned()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Number(number) => Some(number.to_string()),
        Value::String(text) => Some(string(text)),
        Value::Array(items) if items.is_empty() => Some("[]".to_owned()),
        Value::Object(members) if members.is_empty() => Some("{}".to_owned()),
        Value::Array(_) | Value::Object(_) => None,
    }
}

const RESERVED: [&str; 9] = ["true", "false", "null", "yes", "no", "on", "off", "y", "n"];

/// A string as itself where YAML reads it back as that string, and double-quoted (in JSON's escapes, which
/// YAML's double quotes accept) everywhere else.
fn string(text: &str) -> String {
    let mut characters = text.chars();
    let starts_plain = characters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic());
    let rest_plain =
        characters.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | '-'));
    let reserved = RESERVED.iter().any(|word| word.eq_ignore_ascii_case(text));
    if starts_plain && rest_plain && !reserved {
        text.to_owned()
    } else {
        Value::String(text.to_owned()).to_string()
    }
}

/// Writes a non-empty collection, each line indented by `indent` spaces.
fn block(value: &Value, indent: usize, out: &mut String) {
    let pad = " ".repeat(indent);
    match value {
        Value::Object(members) => {
            for (key, member) in members {
                out.push_str(&format!("{pad}{}:", string(key)));
                nested(member, indent, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                match scalar(item) {
                    Some(text) => out.push_str(&format!("{pad}- {text}\n")),
                    None => {
                        let mut inner = String::new();
                        block(item, indent + 2, &mut inner);
                        out.push_str(&pad);
                        out.push_str("- ");
                        out.push_str(inner.get(indent + 2..).unwrap_or_default());
                    }
                }
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

/// What follows `key:`: a scalar on the same line, a collection on the lines below.
fn nested(member: &Value, indent: usize, out: &mut String) {
    match scalar(member) {
        Some(text) => {
            out.push(' ');
            out.push_str(&text);
            out.push('\n');
        }
        None => {
            out.push('\n');
            block(member, indent + 2, out);
        }
    }
}

#[cfg(test)]
#[path = "yaml_test.rs"]
mod yaml_test;
