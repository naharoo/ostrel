use std::collections::BTreeSet;
use std::path::Path;

use serde_json::json;

use super::{arguments_of, unknown_argument};

#[test]
fn an_argument_a_command_does_not_list_is_refused_by_name_with_the_command() {
    let refused = unknown_argument("advance", &json!({"ms": 1, "mss": 2}));
    assert_eq!(
        refused.as_deref(),
        Some("`mss` is not an argument of `advance`")
    );
}

#[test]
fn several_unknown_arguments_are_named_sorted_and_each_in_backticks() {
    let refused = unknown_argument("advance", &json!({"ms": 1, "zeta": 1, "alpha": 2}));
    assert_eq!(
        refused.as_deref(),
        Some("`alpha`, `zeta` is not an argument of `advance`")
    );
}

#[test]
fn a_misspelled_began_of_asleep_is_refused_and_armed_is_not_an_argument_of_it() {
    assert_eq!(
        unknown_argument("asleep", &json!({"wait": "w", "begun": 2})).as_deref(),
        Some("`begun` is not an argument of `asleep`")
    );
    assert_eq!(
        unknown_argument("asleep", &json!({"wait": "w", "armed": 1})).as_deref(),
        Some("`armed` is not an argument of `asleep`")
    );
}

#[test]
fn every_listed_argument_and_the_envelope_pass() {
    assert_eq!(
        unknown_argument("asleep", &json!({"wait": "w", "count": 1})),
        None
    );
    assert_eq!(
        unknown_argument("asleep", &json!({"wait": "w", "began": 2})),
        None
    );
    assert_eq!(unknown_argument("waits", &json!({})), None);
    assert_eq!(
        unknown_argument(
            "advance",
            &json!({"id": "1", "cmd": "advance", "ms": 1, "trace": {}})
        ),
        None
    );
}

#[test]
fn a_command_the_table_does_not_name_is_left_to_be_answered_unknown_command() {
    assert_eq!(
        unknown_argument("no_such_command", &json!({"anything": 1})),
        None
    );
    assert_eq!(arguments_of("no_such_command"), None);
}

#[test]
fn a_command_that_starts_a_call_takes_the_arguments_of_a_call_and_its_own() {
    assert_eq!(
        unknown_argument("start", &json!({"op": "a.v1.S/M", "handle": "h"})),
        None
    );
    assert_eq!(
        unknown_argument(
            "open_stream",
            &json!({"op": "a.v1.S/M", "pattern": "p", "stream": "s"})
        ),
        None
    );
    assert_eq!(
        unknown_argument("call", &json!({"op": "a.v1.S/M", "handle": "h"})).as_deref(),
        Some("`handle` is not an argument of `call`")
    );
}

fn conformance(file: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../sdks/conformance")
        .join(file);
    std::fs::read_to_string(&path).expect("the conformance document reads")
}

/// The commands a document lists in a table whose rows start with a command in backticks, with the arguments of the second column.
fn documented(file: &str) -> Vec<(String, BTreeSet<String>)> {
    let call: BTreeSet<String> = [
        "op",
        "payload",
        "opening",
        "first_item",
        "timeout_ms",
        "key",
        "dedup",
        "user_token",
        "target_group",
        "metadata",
        "request_type",
    ]
    .iter()
    .map(|name| (*name).to_owned())
    .collect();
    let mut rows = Vec::new();
    let mut in_command_table = false;
    for line in conformance(file).lines() {
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        if let [_, "Command", "Arguments", ..] = cells.as_slice() {
            in_command_table = true;
            continue;
        }
        if !line.starts_with('|') {
            in_command_table = false;
        }
        if !in_command_table {
            continue;
        }
        let [_, first, second, _third, ..] = cells.as_slice() else {
            continue;
        };
        let Some(command) = first
            .strip_prefix('`')
            .and_then(|rest| rest.strip_suffix('`'))
        else {
            continue;
        };
        if !command
            .chars()
            .all(|letter| letter.is_ascii_lowercase() || letter == '_')
        {
            continue;
        }
        let mut names: BTreeSet<String> = second
            .split('`')
            .enumerate()
            .filter(|(index, _)| index % 2 == 1)
            .map(|(_, piece)| piece.trim_end_matches('?').to_owned())
            .filter(|piece| {
                !piece.is_empty()
                    && piece
                        .chars()
                        .all(|letter| letter.is_ascii_lowercase() || letter == '_')
            })
            .collect();
        if second.starts_with("a call") {
            names.extend(call.iter().cloned());
        }
        rows.push((command.to_owned(), names));
    }
    rows
}

#[test]
fn the_table_lists_for_every_command_the_arguments_the_documents_list() {
    let mut seen = BTreeSet::new();
    for file in ["vocabulary.md", "PROTOCOL.md"] {
        for (command, expected) in documented(file) {
            let Some(listed) = arguments_of(&command) else {
                continue;
            };
            seen.insert(command.clone());
            let listed: BTreeSet<String> = listed.into_iter().map(str::to_owned).collect();
            assert_eq!(listed, expected, "the arguments of `{command}` in {file}");
        }
    }
    assert!(
        seen.len() >= 30,
        "only {} commands of the documents were found in the table",
        seen.len()
    );
}

#[test]
fn every_command_of_the_table_is_documented() {
    let documented_commands: BTreeSet<String> = ["vocabulary.md", "PROTOCOL.md"]
        .iter()
        .flat_map(|file| documented(file))
        .map(|(command, _)| command)
        .collect();
    for command in [
        "connect",
        "advance",
        "asleep",
        "waits",
        "jitter",
        "call",
        "start",
        "serve",
        "reports",
        "warned",
        "open_stream",
    ] {
        assert!(
            arguments_of(command).is_some(),
            "`{command}` has no row in the table"
        );
        assert!(
            documented_commands.contains(command),
            "`{command}` is not documented"
        );
    }
}
