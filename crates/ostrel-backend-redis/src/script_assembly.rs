//! The shared Lua library cut down, for each script, to the declarations the script reaches.

use std::collections::BTreeSet;

/// One top-level declaration of the shared library, with the comments that lead it.
struct Declaration {
    names: Vec<&'static str>,
    text: &'static str,
    references: BTreeSet<&'static str>,
}

/// The shared Lua library split into its top-level `local` declarations.
pub(crate) struct SharedLibrary {
    preamble: &'static str,
    declarations: Vec<Declaration>,
}

impl SharedLibrary {
    /// Splits `source` at each top-level `local`, together with the comment lines right above it.
    pub(crate) fn parse(source: &'static str) -> Self {
        let lines: Vec<&'static str> = source.split_inclusive('\n').collect();
        let mut starts: Vec<usize> = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            if !line.starts_with("local ") {
                continue;
            }
            let mut start = index;
            while start > 0
                && lines
                    .get(start - 1)
                    .is_some_and(|above| above.starts_with("--"))
            {
                start -= 1;
            }
            starts.push(start);
        }
        let offsets: Vec<usize> = lines
            .iter()
            .scan(0, |offset, line| {
                let at = *offset;
                *offset += line.len();
                Some(at)
            })
            .collect();
        let byte_of = |line: usize| offsets.get(line).copied().unwrap_or(source.len());
        let first = starts.first().map_or(source.len(), |line| byte_of(*line));
        let declarations = starts
            .iter()
            .enumerate()
            .map(|(position, line)| {
                let end = starts
                    .get(position + 1)
                    .map_or(source.len(), |next| byte_of(*next));
                let text = source.get(byte_of(*line)..end).unwrap_or_default();
                Declaration::of(text)
            })
            .collect();
        Self {
            preamble: source.get(..first).unwrap_or_default(),
            declarations,
        }
    }

    /// The names the library declares.
    #[cfg(test)]
    pub(crate) fn names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.declarations
            .iter()
            .flat_map(|declaration| declaration.names.iter().copied())
    }

    /// The names of the library that `assembled` uses and does not declare at its top level: a script
    /// assembled so would call a global that does not exist.
    #[cfg(test)]
    pub(crate) fn missing_from(&self, assembled: &str) -> Vec<&'static str> {
        let declared: BTreeSet<&str> = assembled
            .lines()
            .filter(|line| line.starts_with("local "))
            .flat_map(declared_names)
            .collect();
        let used: BTreeSet<&str> = identifiers(assembled).into_iter().collect();
        self.names()
            .filter(|name| used.contains(name) && !declared.contains(name))
            .collect()
    }

    /// The declarations `body` reaches, directly or through one another, in their original order.
    pub(crate) fn reaching(&self, body: &str) -> String {
        let mut wanted: BTreeSet<&str> = identifiers(body).into_iter().collect();
        let mut included = vec![false; self.declarations.len()];
        loop {
            let mut grew = false;
            for (declaration, taken) in self.declarations.iter().zip(included.iter_mut()) {
                if !*taken && declaration.names.iter().any(|name| wanted.contains(name)) {
                    *taken = true;
                    grew = true;
                    wanted.extend(declaration.references.iter().copied());
                }
            }
            if !grew {
                break;
            }
        }
        let mut trimmed = String::from(self.preamble);
        for (declaration, taken) in self.declarations.iter().zip(included) {
            if taken {
                trimmed.push_str(declaration.text);
            }
        }
        trimmed
    }
}

impl Declaration {
    fn of(text: &'static str) -> Self {
        let header = text
            .lines()
            .find(|line| line.starts_with("local "))
            .unwrap_or_default();
        Self {
            names: declared_names(header),
            text,
            references: identifiers(text).into_iter().collect(),
        }
    }
}

/// The names a top-level `local` line declares: `local function f(`, `local t = {`, `local a, b = 1, 2`.
fn declared_names(line: &str) -> Vec<&str> {
    let declared = line.strip_prefix("local ").unwrap_or_default();
    let declared = declared.strip_prefix("function ").unwrap_or(declared);
    declared
        .split(['(', '='])
        .next()
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect()
}

/// Every name `text` uses as a variable: comments, strings and field names are skipped.
pub(crate) fn identifiers(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        match byte {
            b'-' if bytes.get(at + 1) == Some(&b'-') => {
                at += 2;
                at = match long_bracket_level(bytes, at) {
                    Some(level) => after_long_bracket(bytes, at, level),
                    None => line_end(bytes, at),
                };
            }
            b'"' | b'\'' => at = after_quoted(bytes, at),
            b'[' => match long_bracket_level(bytes, at) {
                Some(level) => at = after_long_bracket(bytes, at, level),
                None => at += 1,
            },
            b'_' | b'a'..=b'z' | b'A'..=b'Z' => {
                let start = at;
                while bytes
                    .get(at)
                    .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
                {
                    at += 1;
                }
                if !is_field(bytes, start)
                    && let Some(word) = text.get(start..at)
                {
                    found.push(word);
                }
            }
            b'0'..=b'9' => {
                while bytes
                    .get(at)
                    .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'.')
                {
                    at += 1;
                }
            }
            _ => at += 1,
        }
    }
    found
}

/// Whether the word at `start` follows a `.` or `:`, which makes it a field and not a variable.
fn is_field(bytes: &[u8], start: usize) -> bool {
    let mut before = start;
    while before > 0 && bytes.get(before - 1).is_some_and(u8::is_ascii_whitespace) {
        before -= 1;
    }
    match before.checked_sub(1).and_then(|at| bytes.get(at)) {
        Some(b':') => true,
        Some(b'.') => before < 2 || bytes.get(before - 2) != Some(&b'.'),
        _ => false,
    }
}

/// The `=` count of a long bracket opening at `at` (`[[`, `[==[`), if one opens there.
fn long_bracket_level(bytes: &[u8], at: usize) -> Option<usize> {
    if bytes.get(at) != Some(&b'[') {
        return None;
    }
    let level = bytes
        .get(at + 1..)?
        .iter()
        .take_while(|byte| **byte == b'=')
        .count();
    (bytes.get(at + 1 + level) == Some(&b'[')).then_some(level)
}

fn after_long_bracket(bytes: &[u8], at: usize, level: usize) -> usize {
    let mut closing = vec![b']'];
    closing.extend(std::iter::repeat_n(b'=', level));
    closing.push(b']');
    let from = at + level + 2;
    bytes
        .get(from..)
        .and_then(|rest| rest.windows(closing.len()).position(|w| w == closing))
        .map_or(bytes.len(), |found| from + found + closing.len())
}

fn line_end(bytes: &[u8], at: usize) -> usize {
    bytes
        .get(at..)
        .and_then(|rest| rest.iter().position(|byte| *byte == b'\n'))
        .map_or(bytes.len(), |found| at + found)
}

fn after_quoted(bytes: &[u8], at: usize) -> usize {
    let Some(&quote) = bytes.get(at) else {
        return bytes.len();
    };
    let mut cursor = at + 1;
    while let Some(&byte) = bytes.get(cursor) {
        match byte {
            b'\\' => cursor += 2,
            b'\n' => return cursor,
            other if other == quote => return cursor + 1,
            _ => cursor += 1,
        }
    }
    bytes.len()
}

#[cfg(test)]
#[path = "script_assembly_test.rs"]
mod script_assembly_test;
