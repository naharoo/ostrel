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
    assert_eq!(error.location().map(|l| l.line), Some(2), "{error}");
}

#[test]
fn unknown_key_is_rejected_at_its_location() {
    let error = from_yaml_str::<Probe>("name: a\nbogus: 1\n").unwrap_err();
    assert!(error.message().contains("unknown field `bogus`"), "{error}");
    assert_eq!(error.location(), Some(Location { line: 2, column: 1 }));
}

#[test]
fn duplicate_key_is_rejected_at_its_location() {
    let error = from_yaml_str::<Probe>("name: a\nname: b\n").unwrap_err();
    assert!(error.message().contains("duplicate"), "{error}");
    assert_eq!(error.location().map(|l| l.line), Some(2));
}

#[test]
fn yaml_1_1_boolean_spelling_is_rejected() {
    let error = from_yaml_str::<Probe>("name: a\nenabled: yes\n").unwrap_err();
    assert_eq!(error.location().map(|l| l.line), Some(2), "{error}");
}

#[test]
fn null_is_rejected_for_a_string() {
    let error = from_yaml_str::<Probe>("name: ~\n").unwrap_err();
    assert_eq!(error.location().map(|l| l.line), Some(1), "{error}");
}

#[test]
fn multiple_documents_are_rejected() {
    let error = from_yaml_str::<Probe>("name: a\n---\nname: b\n").unwrap_err();
    assert!(
        error.message().to_lowercase().contains("document"),
        "{error}"
    );
}

#[test]
fn empty_document_is_rejected() {
    assert!(from_yaml_str::<Probe>("").is_err());
}

#[test]
fn application_tags_are_rejected() {
    let error = from_yaml_str::<Probe>("name: !secret a\n").unwrap_err();
    assert_eq!(error.location().map(|l| l.line), Some(1), "{error}");
}

#[test]
fn error_display_leads_with_the_location() {
    let error = from_yaml_str::<Probe>("name: a\nbogus: 1\n").unwrap_err();
    let shown = error.to_string();
    assert!(shown.starts_with("line 2, column 1: "), "{shown}");
    assert!(shown.contains("unknown field `bogus`"), "{shown}");
}

#[test]
fn error_display_never_echoes_the_offending_source_line() {
    let error = from_yaml_str::<Probe>("name: a\npassword: hunter2\n").unwrap_err();
    assert!(!error.to_string().contains("hunter2"), "{error}");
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
