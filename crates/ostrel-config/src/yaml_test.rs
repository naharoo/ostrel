use serde::Deserialize;

use super::*;

#[derive(Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Probe {
    name: String,
    #[serde(default)]
    enabled: bool,
}

#[test]
fn parses_a_mapping_into_the_target_type() {
    let probe: Probe = from_yaml_str("name: a\nenabled: true\n").unwrap();
    assert_eq!(
        probe,
        Probe {
            name: "a".to_owned(),
            enabled: true
        }
    );
}

#[test]
fn syntax_error_reports_its_location() {
    let error = from_yaml_str::<Probe>("name: a\n  enabled: true\n").unwrap_err();
    assert_eq!(
        error.location(),
        Some(Location {
            line: 2,
            column: 10
        })
    );
}

#[test]
fn unknown_key_is_rejected_at_its_location() {
    let error = from_yaml_str::<Probe>("name: a\nbogus: 1\n").unwrap_err();
    assert_eq!(
        error.message(),
        "unknown field `bogus`, expected one of name, enabled"
    );
    assert_eq!(error.location(), Some(Location { line: 2, column: 1 }));
}

#[test]
fn duplicate_key_is_rejected_at_its_location() {
    let error = from_yaml_str::<Probe>("name: a\nname: b\n").unwrap_err();
    assert_eq!(
        error.message(),
        "duplicate mapping key: name, set DuplicateKeyPolicy in Options if acceptable"
    );
    assert_eq!(error.location(), Some(Location { line: 2, column: 1 }));
}

#[test]
fn yaml_1_1_boolean_spelling_is_rejected() {
    let error = from_yaml_str::<Probe>("name: a\nenabled: yes\n").unwrap_err();
    assert_eq!(
        error.location(),
        Some(Location {
            line: 2,
            column: 10
        })
    );
}

#[test]
fn null_is_rejected_for_a_string() {
    let error = from_yaml_str::<Probe>("name: ~\n").unwrap_err();
    assert_eq!(error.location(), Some(Location { line: 1, column: 7 }));
}

#[test]
fn multiple_documents_are_rejected() {
    let error = from_yaml_str::<Probe>("name: a\n---\nname: b\n").unwrap_err();
    assert_eq!(
        error.message(),
        "multiple YAML documents detected; use from_str_multiple or from_str_multiple_with_options"
    );
    assert_eq!(error.location(), Some(Location { line: 3, column: 1 }));
}

#[test]
fn empty_document_is_rejected() {
    let error = from_yaml_str::<Probe>("").unwrap_err();
    assert_eq!(error.message(), "unexpected end of input");
    assert_eq!(error.location(), Some(Location { line: 1, column: 1 }));
}

#[test]
fn application_tags_are_rejected() {
    let error = from_yaml_str::<Probe>("name: !secret a\n").unwrap_err();
    assert_eq!(
        error.location(),
        Some(Location {
            line: 1,
            column: 15
        })
    );
}

#[test]
fn error_display_leads_with_the_location() {
    let error = from_yaml_str::<Probe>("name: a\nbogus: 1\n").unwrap_err();
    let shown = error.to_string();
    assert_eq!(
        shown,
        "line 2, column 1: unknown field `bogus`, expected one of name, enabled"
    );
}

#[test]
fn error_display_never_echoes_the_offending_source_line() {
    let error = from_yaml_str::<Probe>("name: a\npassword: hunter2\n").unwrap_err();
    assert_eq!(
        error.to_string(),
        "line 2, column 1: unknown field `password`, expected one of name, enabled"
    );
}

#[test]
fn control_characters_in_a_message_become_spaces() {
    let error = from_yaml_str::<Probe>("\"bo\\agus\\tx\": 1\n").unwrap_err();
    assert_eq!(
        error.message(),
        "unknown field `bo gus x`, expected one of name, enabled"
    );
}

#[test]
fn printable_keeps_text_and_blanks_control_characters() {
    assert_eq!(printable('a'), 'a');
    assert_eq!(printable('é'), 'é');
    assert_eq!(printable(' '), ' ');
    assert_eq!(printable('\n'), ' ');
    assert_eq!(printable('\u{7}'), ' ');
    assert_eq!(printable('\u{9b}'), ' ');
}
