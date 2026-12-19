//! Which scenarios a run plays, chosen by name with `*` standing for any run of characters.

/// Whether `name` is chosen by `pattern`.
pub fn chosen(pattern: &str, name: &str) -> bool {
    let expression = pattern
        .split('*')
        .map(regex::escape)
        .collect::<Vec<_>>()
        .join(".*");
    regex::Regex::new(&format!("^{expression}$")).is_ok_and(|expression| expression.is_match(name))
}

#[cfg(test)]
#[path = "selection_test.rs"]
mod selection_test;
