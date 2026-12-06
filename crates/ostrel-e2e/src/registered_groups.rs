//! The groups Redis lists as members of an op: each entry of the set is the group and the registration id
//! behind a unit separator.

const SEPARATOR: char = '\u{1f}';

/// The names of the groups among `entries`, sorted, each once.
pub fn group_names(entries: &[String]) -> Vec<String> {
    let mut names: Vec<String> = entries
        .iter()
        .filter_map(|entry| entry.split_once(SEPARATOR).map(|(group, _reg_id)| group))
        .map(str::to_owned)
        .collect();
    names.sort();
    names.dedup();
    names
}

#[cfg(test)]
#[path = "registered_groups_test.rs"]
mod registered_groups_test;
