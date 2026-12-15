use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::*;
use crate::ClusterConfig;
use crate::test_support::MINIMAL_CONFIG;

/// A file that sets exactly the section `path` names, and the Rust fields a reader of it goes through.
fn setting(path: &str) -> &'static str {
    match path {
        "control.public_url" => "control:\n  public_url: https://ostrel.example.com\n",
        "control.ui" => "control:\n  ui:\n    enabled: true\n",
        "control.mcp" => "control:\n  mcp:\n    allow_writes: true\n",
        "control.session" => "control:\n  session:\n    ttl: 1h\n",
        "auth.control.ui" => {
            "auth:\n  control:\n    issuers: []\n    ui:\n      issuer: corp\n      client_id: ui\n"
        }
        "crypto.payload_encryption.static" => {
            "crypto:\n  payload_encryption:\n    static:\n      keys_env: OSTREL_PAYLOAD_KEYS\n"
        }
        "crypto.payload_encryption.aws_kms" => {
            "crypto:\n  payload_encryption:\n    aws_kms:\n      key_id: k\n"
        }
        "crypto.payload_encryption.dek_rotation" => {
            "crypto:\n  payload_encryption:\n    dek_rotation:\n      max_uses: 5\n"
        }
        "crypto.payload_encryption.dek_cache" => {
            "crypto:\n  payload_encryption:\n    dek_cache:\n      max_entries: 5\n"
        }
        other => panic!("no file is written for the inert section {other}"),
    }
}

fn parsed(extra: &str) -> ClusterConfig {
    ClusterConfig::from_yaml(&format!("{MINIMAL_CONFIG}{extra}")).expect("the file parses")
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
        "{MINIMAL_CONFIG}control:\n  public_url: https://ostrel.example.com\n  ui:\n    enabled: true\n  mcp:\n    allow_writes: true\n  session:\n    ttl: 1h\nauth:\n  control:\n    issuers: []\n    ui:\n      issuer: corp\n      client_id: ui\ncrypto:\n  payload_encryption:\n    static:\n      keys_env: OSTREL_PAYLOAD_KEYS\n    aws_kms:\n      key_id: k\n    dek_rotation:\n      max_uses: 5\n    dek_cache:\n      max_entries: 5\n"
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
        let name = entry.file_name().and_then(|name| name.to_str()).unwrap_or("");
        if ["ostrel-config", "ostrel-e2e", "ostrel-testkit"].contains(&name) {
            continue;
        }
        collect(&entry.join("src"), &mut files);
    }
    files
        .iter()
        .map(|file| std::fs::read_to_string(file).expect("a source file reads"))
        .collect()
}

fn collect(directory: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries {
        let path = entry.expect("an entry reads").path();
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("");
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
    let (parent, field) = read_as.rsplit_once('.').expect("a chain has a parent and a field");
    sources.iter().any(|source| {
        let bytes = source.as_bytes();
        source.match_indices(field).any(|(at, _)| {
            let ends_word = bytes.get(at + field.len()).is_none_or(|byte| !is_word_char(*byte));
            let before = source[..at].trim_end();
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
        yaml.push_str(&format!("{}{key}:\n", "  ".repeat(depth)));
    }
    yaml.push_str(&format!("{}unknown_probe: 1\n", "  ".repeat(path.len())));
    let Err(error) = ClusterConfig::from_yaml(&yaml) else {
        return Vec::new();
    };
    let message = error.message();
    let Some(listed) = message.split_once("expected one of ").map(|(_, listed)| listed) else {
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

/// The Rust field a key of the file is read as, where the two differ.
fn field_of(key: &str) -> &str {
    match key {
        "static" => "static_keys",
        other => other,
    }
}

#[test]
fn every_key_nothing_reads_is_in_the_list_of_inert_sections() {
    let sources = sources_that_read_config();
    let mut paths = Vec::new();
    schema_paths(&[], 3, &mut paths);
    let listed: Vec<&str> = INERT_SECTIONS.iter().map(|section| section.path).collect();

    let unread: Vec<String> = paths
        .iter()
        .filter(|path| path.len() >= 2)
        .map(|path| path.join("."))
        .filter(|path| {
            let keys: Vec<&str> = path.split('.').collect();
            let covered = (1..=keys.len()).any(|end| listed.contains(&keys[..end].join(".").as_str()));
            let (parent, last) = (keys[keys.len() - 2], keys[keys.len() - 1]);
            !covered && !is_read(&sources, &format!("{parent}.{}", field_of(last)))
        })
        .collect();

    assert_eq!(
        unread,
        Vec::<String>::new(),
        "the schema accepts these and no code reads them: list them as inert sections or read them"
    );
}
