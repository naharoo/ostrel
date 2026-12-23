use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use super::*;
use crate::ClusterConfig;
use crate::test_support::MINIMAL_CONFIG;

/// A file that sets exactly the section `path` names, and the Rust fields a reader of it goes through.
fn setting(path: &str) -> &'static str {
    match path {
        "backend.postgres" => "backend:\n  kind: postgres\n  postgres:\n    url_env: U\n",
        "control.public_url" => "control:\n  public_url: https://ostrel.example.com\n",
        "control.ui" => "control:\n  ui:\n    enabled: true\n",
        "control.mcp" => "control:\n  mcp:\n    allow_writes: true\n",
        "control.session" => "control:\n  session:\n    ttl: 1h\n",
        "auth.control.ui" => {
            "auth:\n  control:\n    issuers: []\n    ui:\n      issuer: corp\n      client_id: ui\n"
        }
        other => panic!("no file is written for the inert section {other}"),
    }
}

const MEMORY_BACKEND: &str = "backend:\n  kind: memory\n";

fn parsed(extra: &str) -> ClusterConfig {
    let base = if extra.starts_with("backend:") {
        MINIMAL_CONFIG.replace(MEMORY_BACKEND, "")
    } else {
        MINIMAL_CONFIG.to_owned()
    };
    ClusterConfig::from_yaml(&format!("{base}{extra}")).expect("the file parses")
}

#[test]
fn a_config_that_sets_none_of_them_has_no_inert_section_set() {
    assert_eq!(inert_sections_set(&parsed("")), Vec::<&str>::new());
}

#[test]
fn a_file_that_sets_one_inert_section_names_exactly_that_section() {
    for section in INERT_SECTIONS {
        assert_eq!(
            inert_sections_set(&parsed(setting(section.path))),
            vec![section.path],
            "{}",
            section.path
        );
    }
}

#[test]
fn a_file_that_sets_every_inert_section_names_each_once_in_the_order_of_the_list() {
    let merged = ClusterConfig::from_yaml(&format!(
        "{}control:\n  public_url: https://ostrel.example.com\n  ui:\n    enabled: true\n  mcp:\n    allow_writes: true\n  session:\n    ttl: 1h\nauth:\n  control:\n    issuers: []\n    ui:\n      issuer: corp\n      client_id: ui\n",
        MINIMAL_CONFIG.replace(
            MEMORY_BACKEND,
            "backend:\n  kind: postgres\n  postgres:\n    url_env: U\n"
        )
    ))
    .expect("the file parses");

    assert_eq!(
        inert_sections_set(&merged),
        INERT_SECTIONS
            .iter()
            .map(|section| section.path)
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_section_the_file_writes_at_its_defaults_is_not_a_section_it_sets() {
    let written = parsed("control:\n  mcp:\n    enabled: true\n    allow_writes: false\n");

    assert_eq!(inert_sections_set(&written), Vec::<&str>::new());
}

#[test]
fn every_inert_section_is_listed_once() {
    let paths: BTreeSet<&str> = INERT_SECTIONS.iter().map(|section| section.path).collect();

    assert_eq!(paths.len(), INERT_SECTIONS.len());
}

/// The Rust source of every crate that runs a node or serves a request, which is where a config key is read:
/// not the config crate that defines it, and not code that only tests, builds or demonstrates.
fn sources_that_read_config() -> Vec<String> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&crates).expect("the crates directory reads") {
        let entry = entry.expect("an entry reads").path();
        let name = entry
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if ["ostrel-config", "ostrel-e2e", "ostrel-testkit"].contains(&name) {
            continue;
        }
        collect(&entry.join("src"), &mut files);
    }
    files
        .iter()
        .map(|file| std::fs::read_to_string(file).expect("a source file reads"))
        .map(|source| without_comments(&source))
        .collect()
}

/// `source` with every comment (line, doc and block) and the text of every string literal blanked, which is
/// what leaves only code to read a key from: a comment that names `parent.field` reads nothing.
fn without_comments(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let mut code = String::with_capacity(source.len());
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        let next = chars.get(at + 1).copied();
        match (c, next) {
            ('/', Some('/')) => {
                while chars.get(at).is_some_and(|c| *c != '\n') {
                    at += 1;
                }
            }
            ('/', Some('*')) => {
                let mut depth = 0_usize;
                loop {
                    match (chars.get(at), chars.get(at + 1)) {
                        (Some('/'), Some('*')) => {
                            depth += 1;
                            at += 2;
                        }
                        (Some('*'), Some('/')) => {
                            depth -= 1;
                            at += 2;
                            if depth == 0 {
                                break;
                            }
                        }
                        (Some(_), _) => at += 1,
                        (None, _) => break,
                    }
                }
                code.push(' ');
            }
            ('r', Some('"' | '#')) if is_raw_string_start(&chars, at) => {
                let hashes = chars[at + 1..].iter().take_while(|c| **c == '#').count();
                at += hashes + 2;
                while chars.get(at).is_some() && !closes_raw_string(&chars, at, hashes) {
                    at += 1;
                }
                at += hashes + 1;
                code.push_str("\"\"");
            }
            ('"', _) => {
                at += 1;
                while let Some(&inside) = chars.get(at) {
                    at += if inside == '\\' { 2 } else { 1 };
                    if inside == '"' {
                        break;
                    }
                }
                code.push_str("\"\"");
            }
            ('\'', _) if is_char_literal(&chars, at) => {
                at += if chars.get(at + 1) == Some(&'\\') {
                    4
                } else {
                    3
                };
                code.push_str("' '");
            }
            _ => {
                code.push(c);
                at += 1;
            }
        }
    }
    code
}

fn is_raw_string_start(chars: &[char], at: usize) -> bool {
    let before_is_word = at
        .checked_sub(1)
        .and_then(|before| chars.get(before))
        .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_');
    let hashes = chars[at + 1..].iter().take_while(|c| **c == '#').count();
    !before_is_word && chars.get(at + 1 + hashes) == Some(&'"')
}

fn closes_raw_string(chars: &[char], at: usize, hashes: usize) -> bool {
    chars.get(at) == Some(&'"') && (1..=hashes).all(|offset| chars.get(at + offset) == Some(&'#'))
}

/// Whether the quote at `at` opens a character literal (`'x'`, `'\\n'`) and not a lifetime.
fn is_char_literal(chars: &[char], at: usize) -> bool {
    match (chars.get(at + 1), chars.get(at + 2), chars.get(at + 3)) {
        (Some('\\'), Some(_), Some('\'')) => true,
        (Some(c), Some('\''), _) => *c != '\'',
        _ => false,
    }
}

fn collect(directory: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries {
        let path = entry.expect("an entry reads").path();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if path.is_dir() {
            if name != "tests" {
                collect(&path, files);
            }
        } else if path.extension().is_some_and(|extension| extension == "rs")
            && !name.ends_with("_test.rs")
            && name != "test_support.rs"
        {
            files.push(path);
        }
    }
}

fn is_word_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Whether some source reads the field chain `read_as` (`parent.field`) of a config value: the parent as a whole
/// word, a dot, and the field as a whole word, whitespace allowed round the dot. It cannot see a field read
/// through a destructuring pattern or through a variable named otherwise; a reader written that way is
/// found by the list of inert sections failing the day the section is built, not before.
fn is_read(sources: &[String], read_as: &str) -> bool {
    let (parent, field) = read_as
        .rsplit_once('.')
        .expect("a chain has a parent and a field");
    sources.iter().any(|source| {
        let bytes = source.as_bytes();
        source.match_indices(field).any(|(at, _)| {
            let ends_word = bytes
                .get(at + field.len())
                .is_none_or(|byte| !is_word_char(*byte));
            let Some(before) = source.get(..at).map(str::trim_end) else {
                return false;
            };
            let Some(before) = before.strip_suffix('.') else {
                return false;
            };
            let Some(before) = before.trim_end().strip_suffix(parent) else {
                return false;
            };
            let starts_word = before
                .as_bytes()
                .last()
                .is_none_or(|byte| !is_word_char(*byte));
            ends_word && starts_word
        })
    })
}

#[test]
fn no_listed_section_has_a_reader() {
    let sources = sources_that_read_config();

    let read: Vec<&str> = INERT_SECTIONS
        .iter()
        .filter(|section| is_read(&sources, section.read_as))
        .map(|section| section.path)
        .collect();

    assert_eq!(
        read,
        Vec::<&str>::new(),
        "these sections are read now: take them out of the list of inert sections"
    );
}

/// The keys under `path` the schema accepts, found by offering it a key it does not know: the error lists the
/// keys it expected. A key that holds no section of keys has no such list.
fn children_of(path: &[&str]) -> Vec<String> {
    let mut yaml = String::new();
    for (depth, key) in path.iter().enumerate() {
        writeln!(yaml, "{}{key}:", "  ".repeat(depth)).expect("a string takes text");
    }
    writeln!(yaml, "{}unknown_probe: 1", "  ".repeat(path.len())).expect("a string takes text");
    let Err(error) = ClusterConfig::from_yaml(&yaml) else {
        return Vec::new();
    };
    let message = error.message();
    let Some(listed) = message
        .split_once("expected one of ")
        .map(|(_, listed)| listed)
    else {
        return Vec::new();
    };
    listed
        .split(", ")
        .map(|key| key.trim_matches('`').to_owned())
        .collect()
}

fn schema_paths(prefix: &[&str], depth: usize, found: &mut Vec<Vec<String>>) {
    for child in children_of(prefix) {
        let mut path: Vec<&str> = prefix.to_vec();
        path.push(&child);
        found.push(path.iter().map(|key| (*key).to_owned()).collect());
        if depth > 1 {
            schema_paths(&path, depth - 1, found);
        }
    }
}

/// The Rust field a key of the file is read as, where the two differ: a secret is written as `<key>_env` or
/// `<key>_file` and held as `<key>`.
fn field_of(key: &str) -> &str {
    match key {
        "static" => "static_keys",
        other => other
            .strip_suffix("_env")
            .or_else(|| other.strip_suffix("_file"))
            .unwrap_or(other),
    }
}

/// Whether some source reads a field of that name through any receiver. This is looser than [`is_read`], which
/// names the parent: a section that nothing reads under any receiver is certainly unread, and one that shares its
/// name with a field that is read elsewhere is not seen, which is what the strict check on the listed sections
/// makes up for once they are listed.
fn is_read_anywhere(sources: &[String], field: &str) -> bool {
    sources.iter().any(|source| {
        source.match_indices(field).any(|(at, _)| {
            let ends_word = source
                .as_bytes()
                .get(at + field.len())
                .is_none_or(|byte| !is_word_char(*byte));
            ends_word
                && source
                    .get(..at)
                    .is_some_and(|before| before.trim_end().ends_with('.'))
        })
    })
}

/// Keys that code reads through a name or a receiver the search by `parent.field` does not see: destructured,
/// handed on whole to the crate that reads them, or held under another variable. Each is checked to be read under
/// its field name by some receiver, so an entry cannot stand for a key nothing reads at all.
const READ_UNDER_OTHER_NAMES: [&str; 43] = [
    "backend.redis.key_prefix",
    "defaults.op_policy.dispatch",
    "defaults.op_policy.delivery",
    "defaults.op_policy.timeout",
    "defaults.op_policy.attempt_timeout",
    "defaults.op_policy.wait_for_responder",
    "defaults.op_policy.retry",
    "defaults.op_policy.max_redeliveries",
    "defaults.op_policy.expose",
    "defaults.op_policy.collect",
    "defaults.op_policy.stream",
    "defaults.op_policy.progress_interval",
    "defaults.op_policy.max_request_bytes",
    "defaults.op_policy.max_response_bytes",
    "defaults.op_policy.group_max_in_flight",
    "defaults.op_policy.result_retention",
    "defaults.op_policy.encrypt_payloads",
    "defaults.op_policy.inspectable",
    "defaults.op_policy.log_payloads",
    "defaults.op_policy.json_unknown_fields",
    "defaults.op_policy.forward_token",
    "metadata.max_entries",
    "metadata.max_total_bytes",
    "auth.client.issuer",
    "auth.client.token_endpoint",
    "auth.client.audience",
    "backend.redis.mode",
    "backend.redis.sentinel",
    "backend.redis.tls",
    "backend.redis.pool_size",
    "backend.redis.pubsub_connections",
    "backend.redis.command_timeout",
    "defaults.op_policy.idempotency",
    "defaults.op_policy.group_selection",
    "tenancy.tenant",
    "auth.client.token_ttl",
    "auth.client.clients",
    "auth.client.clients_files",
    "auth.cel.max_expression_length",
    "auth.cel.max_cost",
    "auth.cel.eval_timeout",
    "crypto.payload_encryption.dek_rotation",
    "crypto.payload_encryption.dek_cache",
];

/// The keys of the schema, down to the third level, that no code reads as `parent.field` and no listed
/// section covers.
fn unread_and_unlisted(sources: &[String]) -> Vec<String> {
    let mut paths = Vec::new();
    schema_paths(&[], 3, &mut paths);
    let listed: Vec<&str> = INERT_SECTIONS.iter().map(|section| section.path).collect();
    paths
        .iter()
        .filter(|path| path.len() >= 2)
        .map(|path| path.join("."))
        .filter(|path| {
            let keys: Vec<&str> = path.split('.').collect();
            let covered =
                (1..=keys.len()).any(|end| listed.contains(&keys[..end].join(".").as_str()));
            let (parent, last) = (keys[keys.len() - 2], keys[keys.len() - 1]);
            !covered && !is_read(sources, &format!("{parent}.{}", field_of(last)))
        })
        .collect()
}

#[test]
fn every_key_nothing_reads_is_in_the_list_of_inert_sections() {
    let sources = sources_that_read_config();

    let unexplained: Vec<String> = unread_and_unlisted(&sources)
        .into_iter()
        .filter(|path| !READ_UNDER_OTHER_NAMES.contains(&path.as_str()))
        .collect();

    assert_eq!(
        unexplained,
        Vec::<String>::new(),
        "the schema accepts these and no code reads them: list them as inert sections or read them"
    );
}

#[test]
fn every_key_read_under_another_name_is_read_under_its_own() {
    let sources = sources_that_read_config();

    let unread: Vec<&str> = READ_UNDER_OTHER_NAMES
        .into_iter()
        .filter(|path| {
            let last = path.rsplit('.').next().expect("a path has a last key");
            !is_read_anywhere(&sources, field_of(last))
        })
        .collect();

    assert_eq!(unread, Vec::<&str>::new());
}

#[test]
fn a_line_comment_and_a_doc_comment_are_not_code() {
    let source = "// config.node.a\n/// config.node.b\n//! config.node.c\nlet x = 1;\n";

    let code = without_comments(source);

    assert!(!is_read(std::slice::from_ref(&code), "node.a"), "{code:?}");
    assert!(!is_read(std::slice::from_ref(&code), "node.b"), "{code:?}");
    assert!(!is_read(std::slice::from_ref(&code), "node.c"), "{code:?}");
    assert!(code.contains("let x = 1;"), "{code:?}");
}

#[test]
fn a_block_comment_nested_or_over_several_lines_is_not_code() {
    let source = "/* config.node.a /* config.node.b */\n config.node.c */ config.node.d";

    let code = without_comments(source);

    for key in ["node.a", "node.b", "node.c"] {
        assert!(
            !is_read(std::slice::from_ref(&code), key),
            "{key}: {code:?}"
        );
    }
    assert!(is_read(std::slice::from_ref(&code), "node.d"), "{code:?}");
}

#[test]
fn the_text_of_a_string_literal_is_not_code_and_a_slash_pair_inside_one_starts_no_comment() {
    let source = "let a = \"config.node.a\"; let url = \"http://x\\\"y\"; config.node.b";

    let code = without_comments(source);

    assert!(!is_read(std::slice::from_ref(&code), "node.a"), "{code:?}");
    assert!(is_read(std::slice::from_ref(&code), "node.b"), "{code:?}");
}

#[test]
fn a_raw_string_and_a_quote_character_do_not_hide_the_code_after_them() {
    let source = "let a = r#\"config.node.a // \"x\"#; let q = '\"'; config.node.b";

    let code = without_comments(source);

    assert!(!is_read(std::slice::from_ref(&code), "node.a"), "{code:?}");
    assert!(is_read(std::slice::from_ref(&code), "node.b"), "{code:?}");
}

#[test]
fn a_read_next_to_a_comment_on_the_same_line_is_still_a_read() {
    let source = "let a = config.node.a; // config.node.b";

    let code = without_comments(source);

    assert!(is_read(std::slice::from_ref(&code), "node.a"), "{code:?}");
    assert!(!is_read(std::slice::from_ref(&code), "node.b"), "{code:?}");
}

#[test]
fn the_crypto_sections_are_read_by_a_node_and_no_longer_inert() {
    let paths: Vec<&str> = INERT_SECTIONS.iter().map(|section| section.path).collect();

    for section in [
        "crypto.payload_encryption.static",
        "crypto.payload_encryption.aws_kms",
        "crypto.payload_encryption.dek_rotation",
        "crypto.payload_encryption.dek_cache",
    ] {
        assert!(!paths.contains(&section), "{section}");
    }
    let code = sources_that_read_config().join("\n");
    for field in ["static_keys", "aws_kms", "dek_rotation", "dek_cache"] {
        assert!(code.contains(&format!(".{field}")), "nothing reads {field}");
    }
}
