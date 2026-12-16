//! The field name that carries a payload on a log line belongs to one place.

use std::error::Error;
use std::path::Path;

type Ok = Result<(), Box<dyn Error>>;

/// The one file that writes a payload, and so the one that may name a log field `json`.
const PAYLOAD_LOG: &str = "ostrel-core/src/payload_log.rs";

const RESERVED_FIELD: &str = "json";

const LOG_MACROS: [&str; 9] = [
    "trace!(", "debug!(", "info!(", "warn!(", "error!(", "event!(", "span!(", "_span!(", "log!(",
];

fn collect_sources(
    crates: &Path,
    directory: &Path,
    into: &mut Vec<(String, String)>,
) -> Result<(), Box<dyn Error>> {
    for entry in std::fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_sources(crates, &path, into)?;
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let relative = path
                .strip_prefix(crates)?
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            into.push((relative, std::fs::read_to_string(&path)?));
        }
    }
    Ok(())
}

fn is_test_code(relative: &str) -> bool {
    relative.ends_with("_test.rs")
        || relative.contains("/tests/")
        || relative.contains("test_support")
}

/// The text of the log macro call that opens right after `start`, up to its closing parenthesis.
fn call_text(text: &str, start: usize) -> &str {
    let mut depth = 1_usize;
    let mut in_string = false;
    let mut escaped = false;
    let rest = text.get(start..).unwrap_or_default();
    for (offset, character) in rest.char_indices() {
        if in_string {
            match (escaped, character) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => in_string = false,
                (false, _) => {}
            }
            continue;
        }
        match character {
            '"' => in_string = true,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return rest.get(..offset).unwrap_or_default();
                }
            }
            _ => {}
        }
    }
    rest
}

/// Whether a log macro call names a field `json`: `json = x`, `%json`, `?json` or a bare `json`.
fn names_the_field(call: &str) -> bool {
    let mut outside = String::new();
    let mut in_string = false;
    let mut escaped = false;
    for character in call.chars() {
        if in_string {
            match (escaped, character) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => in_string = false,
                (false, _) => {}
            }
        } else if character == '"' {
            in_string = true;
            outside.push(' ');
        } else {
            outside.push(character);
        }
    }
    outside.split(',').any(|argument| {
        let argument = argument.trim().trim_start_matches(['%', '?']);
        let name = argument.split('=').next().unwrap_or_default().trim();
        name == RESERVED_FIELD
    })
}

/// Whether the text records a value on a span under the name `json`: `span.record("json", ...)`.
fn records_the_field(text: &str) -> bool {
    const RECORD: &str = "record(";
    text.match_indices(RECORD).any(|(at, _)| {
        call_text(text, at + RECORD.len())
            .split(',')
            .next()
            .is_some_and(|first| first.trim() == "\"json\"")
    })
}

/// The files of `files` that are not the payload log and name a log field `json`.
fn files_that_name_the_field(files: &[(String, String)]) -> Vec<String> {
    let mut offenders = Vec::new();
    for (relative, text) in files {
        if relative == PAYLOAD_LOG || is_test_code(relative) {
            continue;
        }
        if records_the_field(text) {
            offenders.push(relative.clone());
        }
        for macro_open in LOG_MACROS {
            for (at, _) in text.match_indices(macro_open) {
                if names_the_field(call_text(text, at + macro_open.len())) {
                    offenders.push(relative.clone());
                }
            }
        }
    }
    offenders.sort();
    offenders.dedup();
    offenders
}

fn file(relative: &str, text: &str) -> (String, String) {
    (relative.to_owned(), text.to_owned())
}

#[test]
fn a_log_call_that_names_a_field_json_outside_the_payload_log_is_an_offender() {
    let files = [
        file(
            "ostrel-core/src/payload_log.rs",
            "tracing::debug!(%json, bytes = 1, \"a\");",
        ),
        file(
            "ostrel-core/src/a.rs",
            "tracing::info!(json = %body, \"x\");",
        ),
        file("ostrel-core/src/b.rs", "tracing::warn!(%json, \"x\");"),
        file("ostrel-core/src/c.rs", "tracing::debug!(?json);"),
        file(
            "ostrel-core/src/d.rs",
            "tracing::info_span!(\"call\", json = 1)",
        ),
        file(
            "ostrel-core/src/e.rs",
            "tracing::info!(\"json = a payload\", reason = %error);",
        ),
        file(
            "ostrel-core/src/f.rs",
            "tracing::info!(json_lines = 1, \"x\");",
        ),
        file("ostrel-core/src/g_test.rs", "tracing::info!(json = 1);"),
        file(
            "ostrel-core/src/h.rs",
            "span.record(\"json\", tracing::field::display(&body));",
        ),
        file(
            "ostrel-core/src/i.rs",
            "Span::current().record( \"json\" , &body);",
        ),
        file(
            "ostrel-core/src/j.rs",
            "span.record(\"json_lines\", 1); span.record(name, 1);",
        ),
    ];

    assert_eq!(
        files_that_name_the_field(&files),
        [
            "ostrel-core/src/a.rs",
            "ostrel-core/src/b.rs",
            "ostrel-core/src/c.rs",
            "ostrel-core/src/d.rs",
            "ostrel-core/src/h.rs",
            "ostrel-core/src/i.rs"
        ]
    );
}

#[test]
fn only_the_payload_log_names_a_log_field_json_in_any_crate_of_the_workspace() -> Ok {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for member in std::fs::read_dir(&crates)? {
        let sources = member?.path().join("src");
        if sources.is_dir() {
            collect_sources(&crates, &sources, &mut files)?;
        }
    }
    let payload_log = files
        .iter()
        .find(|(relative, _)| relative == PAYLOAD_LOG)
        .ok_or("the scan reaches the payload log")?;
    assert!(
        names_the_field(call_text(
            &payload_log.1,
            payload_log.1.find("debug!(").ok_or("a debug call")? + "debug!(".len()
        )),
        "the payload log names the field the scan looks for"
    );

    assert_eq!(files_that_name_the_field(&files), Vec::<String>::new());
    Ok(())
}
