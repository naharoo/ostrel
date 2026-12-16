//! What a page of the guide may cite of the node: the metrics it exposes and the config keys it reads.

use std::collections::BTreeSet;

use serde_json::Value;

/// The metric names `text` cites, each once and sorted, without the `_bucket`, `_sum` and `_count` a histogram's
/// series add.
pub fn metric_names(text: &str) -> Vec<String> {
    let mut names = BTreeSet::new();
    let mut rest = text;
    while let Some(at) = rest.find("ostrel_") {
        let from_name = rest.get(at..).unwrap_or_default();
        let before = rest.get(..at).and_then(|before| before.chars().next_back());
        let end = from_name
            .find(|c: char| !(c.is_ascii_lowercase() || c == '_'))
            .unwrap_or(from_name.len());
        let name = from_name.get(..end).unwrap_or_default();
        if !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            names.insert(base_of(name.trim_end_matches('_')).to_owned());
        }
        rest = from_name.get(end..).unwrap_or_default();
    }
    names.into_iter().collect()
}

fn base_of(name: &str) -> &str {
    ["_bucket", "_sum", "_count"]
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .unwrap_or(name)
}

/// The metrics `text` cites that are not among `known`.
pub fn unknown_metrics(text: &str, known: &[&str]) -> Vec<String> {
    metric_names(text)
        .into_iter()
        .filter(|name| !known.contains(&name.as_str()))
        .collect()
}

const FILE_EXTENSIONS: [&str; 10] = [
    "yaml", "yml", "json", "md", "rs", "toml", "sh", "pem", "proto", "txt",
];

/// The config keys `text` cites: each backticked token of lowercase words joined by dots, that does not end in
/// the extension of a file, sorted and once each.
pub fn cited_keys(text: &str) -> Vec<String> {
    text.split('`')
        .skip(1)
        .step_by(2)
        .filter(|token| is_key(token))
        .map(str::to_owned)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn is_key(token: &str) -> bool {
    let words: Vec<&str> = token.split('.').collect();
    words.len() > 1
        && words.iter().all(|word| {
            !word.is_empty() && word.chars().all(|c| c.is_ascii_lowercase() || c == '_')
        })
        && words
            .last()
            .is_some_and(|last| !FILE_EXTENSIONS.contains(last))
}

/// Every dotted path of the objects in `config`; the path of an array is in it, what is inside an array is not.
pub fn config_paths(config: &Value) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    collect_paths(config, "", &mut paths);
    paths
}

fn collect_paths(value: &Value, prefix: &str, paths: &mut BTreeSet<String>) {
    let Value::Object(members) = value else {
        return;
    };
    for (key, member) in members {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        paths.insert(path.clone());
        collect_paths(member, &path, paths);
    }
}

/// The keys `text` cites that are not among `paths`.
pub fn unknown_keys(text: &str, paths: &BTreeSet<String>) -> Vec<String> {
    cited_keys(text)
        .into_iter()
        .filter(|key| !paths.contains(key))
        .collect()
}

#[cfg(test)]
#[path = "guide_check_test.rs"]
mod guide_check_test;
