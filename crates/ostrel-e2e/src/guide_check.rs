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

/// The label names `expression` selects with (`{label="value"}`) or groups and matches by (`by`, `without`, `on`,
/// `ignoring`, `group_left`, `group_right`), each once and sorted.
pub fn cited_labels(expression: &str) -> Vec<String> {
    let bare = without_quoted(expression);
    let mut labels = BTreeSet::new();
    for selector in delimited(&bare, '{', '}') {
        for matcher in selector.split(',') {
            let name: String = matcher
                .trim()
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                labels.insert(name);
            }
        }
    }
    for keyword in [
        "by",
        "without",
        "on",
        "ignoring",
        "group_left",
        "group_right",
    ] {
        for at in keyword_starts(&bare, keyword) {
            let after = bare
                .get(at + keyword.len()..)
                .unwrap_or_default()
                .trim_start();
            if let Some(list) = after.strip_prefix('(') {
                for name in list.split(')').next().unwrap_or_default().split(',') {
                    if !name.trim().is_empty() {
                        labels.insert(name.trim().to_owned());
                    }
                }
            }
        }
    }
    labels.into_iter().collect()
}

fn without_quoted(text: &str) -> String {
    let mut bare = String::new();
    let mut quoted = false;
    for c in text.chars() {
        if c == '"' {
            quoted = !quoted;
        } else if !quoted {
            bare.push(c);
        }
    }
    bare
}

fn delimited(text: &str, open: char, close: char) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(open) {
        let inside = rest.get(start + open.len_utf8()..).unwrap_or_default();
        let Some(end) = inside.find(close) else { break };
        found.push(inside.get(..end).unwrap_or_default());
        rest = inside.get(end..).unwrap_or_default();
    }
    found
}

fn keyword_starts(text: &str, keyword: &str) -> Vec<usize> {
    text.match_indices(keyword)
        .filter(|(at, _)| {
            let before = text.get(..*at).and_then(|head| head.chars().next_back());
            let after = text
                .get(at + keyword.len()..)
                .and_then(|tail| tail.chars().next());
            !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
                && !after.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        })
        .map(|(at, _)| at)
        .collect()
}

/// The expression of each row of the tables under the heading `heading`: the code of the row's second column,
/// joined by a space when the cell has more than one span of code.
pub fn alert_expressions(text: &str, heading: &str) -> Vec<String> {
    let title = format!("## {heading}");
    text.lines()
        .skip_while(|line| *line != title)
        .skip(1)
        .take_while(|line| !line.starts_with("## "))
        .filter(|line| line.starts_with('|'))
        .filter_map(|row| row.split('|').nth(2))
        .map(|cell| {
            cell.split('`')
                .skip(1)
                .step_by(2)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|expression| !expression.is_empty())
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
