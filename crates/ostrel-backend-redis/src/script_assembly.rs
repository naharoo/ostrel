//! The shared Lua library cut down, for each script, to the declarations the script reaches.

use std::collections::BTreeSet;

use thiserror::Error;

/// One top-level declaration of the shared library, with the comments that lead it.
struct Declaration {
    names: Vec<&'static str>,
    text: &'static str,
    references: Vec<Use<'static>>,
    table: Option<Table>,
}

/// A declaration `local name = {` of fields, which a script may carry in part.
struct Table {
    head: &'static str,
    fields: Vec<Field>,
    tail: &'static str,
}

struct Field {
    name: &'static str,
    text: &'static str,
    references: Vec<Use<'static>>,
}

/// A use of a name: bare, or as `name.field`.
type Use<'a> = (&'a str, Option<&'a str>);

/// A shared library the split cannot trust.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub(crate) enum LibraryError {
    #[error(
        "line {line} of the shared library is `{text}`: a top-level line is a `local` declaration, `end`, `}}`, a comment or blank"
    )]
    StrayLine { line: usize, text: String },
}

/// A use of `table.field` that the split of the table found no field for.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error(
    "`{table}.{field}` is not a field of the table `{table}` of the shared library: a field starts a line as two spaces, its name and ` = `"
)]
pub(crate) struct UnknownField {
    pub(crate) table: String,
    pub(crate) field: String,
}

/// A script the library cannot assemble.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error(
    "script `{script}` uses `{table}.{field}`, which is not a field of the table `{table}` of the shared library: a field starts a line as two spaces, its name and ` = `"
)]
pub(crate) struct AssemblyError {
    script: String,
    table: String,
    field: String,
}

/// The shared Lua library split into its top-level `local` declarations.
pub(crate) struct SharedLibrary {
    preamble: &'static str,
    declarations: Vec<Declaration>,
}

impl SharedLibrary {
    /// Splits `source` at each top-level `local`, together with the comment lines right above it. A top-level
    /// line that is neither a `local`, `end`, `}`, a comment nor blank would be tied to the declaration above
    /// without its references ever followed, so the library is refused.
    pub(crate) fn parse(source: &'static str) -> Result<Self, LibraryError> {
        for (index, line) in source.lines().enumerate() {
            let top_level = line.starts_with(|c: char| !c.is_whitespace());
            if top_level
                && !(line.starts_with("local ")
                    || line.starts_with("--")
                    || line == "end"
                    || line == "}")
            {
                return Err(LibraryError::StrayLine {
                    line: index + 1,
                    text: line.to_owned(),
                });
            }
        }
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
        Ok(Self {
            preamble: source.get(..first).unwrap_or_default(),
            declarations,
        })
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

    /// The fields `table.field` of the library's tables that `assembled` uses and whose table, as `assembled`
    /// carries it, lacks: a field the split did not find is lacking too.
    #[cfg(test)]
    pub(crate) fn missing_fields_from(&self, assembled: &str) -> Vec<String> {
        let used: BTreeSet<Use<'_>> = uses(assembled).into_iter().collect();
        let mut missing = Vec::new();
        for declaration in &self.declarations {
            let (Some(table), Some(name)) = (&declaration.table, declaration.names.first()) else {
                continue;
            };
            let opening = format!("local {name} = {{\n");
            let carried = assembled
                .find(&opening)
                .and_then(|at| assembled.get(at..))
                .map_or("", |from| from.split("\n}").next().unwrap_or_default());
            let mut wanted: Vec<&str> = used
                .iter()
                .filter(|(table_name, _)| table_name == name)
                .filter_map(|(_, field)| *field)
                .collect();
            wanted.sort_by_key(|field| {
                table
                    .fields
                    .iter()
                    .position(|known| known.name == *field)
                    .unwrap_or(usize::MAX)
            });
            for field in wanted {
                let found = table
                    .fields
                    .iter()
                    .find(|known| known.name == field)
                    .is_some_and(|known| carried.contains(known.text.trim_end_matches('\n')));
                if !found {
                    missing.push(format!("{name}.{field}"));
                }
            }
        }
        missing
    }

    /// The text of the script `script` whose body is `body`: the declarations it reaches.
    pub(crate) fn assemble(&self, script: &str, body: &str) -> Result<String, AssemblyError> {
        self.reaching(body).map_err(|unknown| AssemblyError {
            script: script.to_owned(),
            table: unknown.table,
            field: unknown.field,
        })
    }

    /// The declarations `body` reaches, directly or through one another, in their original order. A table is
    /// carried with the fields reached through `table.field` only, unless the table is used as a whole.
    pub(crate) fn reaching(&self, body: &str) -> Result<String, UnknownField> {
        let mut wanted = Wanted::default();
        wanted.add(uses(body));
        let mut included = vec![false; self.declarations.len()];
        let mut fields: Vec<BTreeSet<&str>> = vec![BTreeSet::new(); self.declarations.len()];
        loop {
            let mut grew = false;
            for ((declaration, taken), carried) in self
                .declarations
                .iter()
                .zip(included.iter_mut())
                .zip(fields.iter_mut())
            {
                let Some(name) = declaration
                    .names
                    .iter()
                    .find(|name| wanted.names.contains(*name))
                else {
                    continue;
                };
                let Some(table) = &declaration.table else {
                    if !*taken {
                        *taken = true;
                        grew = true;
                        wanted.add(declaration.references.iter().copied());
                    }
                    continue;
                };
                *taken = true;
                for field in &table.fields {
                    let reached =
                        wanted.whole.contains(name) || wanted.fields.contains(&(*name, field.name));
                    if reached && carried.insert(field.name) {
                        grew = true;
                        wanted.add(field.references.iter().copied());
                    }
                }
            }
            if !grew {
                break;
            }
        }
        for declaration in &self.declarations {
            let (Some(table), Some(name)) = (&declaration.table, declaration.names.first()) else {
                continue;
            };
            if let Some((_, field)) = wanted
                .fields
                .iter()
                .find(|(used, field)| used == name && !table.fields.iter().any(|f| f.name == *field))
            {
                return Err(UnknownField {
                    table: (*name).to_owned(),
                    field: (*field).to_owned(),
                });
            }
        }
        let mut trimmed = String::from(self.preamble);
        for ((declaration, taken), carried) in self.declarations.iter().zip(included).zip(&fields) {
            if !taken {
                continue;
            }
            match &declaration.table {
                None => trimmed.push_str(declaration.text),
                Some(table) => {
                    trimmed.push_str(table.head);
                    for field in table.fields.iter().filter(|f| carried.contains(f.name)) {
                        trimmed.push_str(field.text);
                    }
                    trimmed.push_str(table.tail);
                }
            }
        }
        Ok(trimmed)
    }
}

/// What the text reached so far uses: every name, those used bare, and the fields used as `name.field`.
#[derive(Default)]
struct Wanted<'a> {
    names: BTreeSet<&'a str>,
    whole: BTreeSet<&'a str>,
    fields: BTreeSet<(&'a str, &'a str)>,
}

impl<'a> Wanted<'a> {
    fn add(&mut self, used: impl IntoIterator<Item = (&'a str, Option<&'a str>)>) {
        for (name, field) in used {
            self.names.insert(name);
            match field {
                Some(field) => self.fields.insert((name, field)).then_some(()),
                None => self.whole.insert(name).then_some(()),
            };
        }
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
            references: uses(text),
            table: Table::of(text, header),
        }
    }
}

impl Table {
    /// The table of a `local name = {` declaration whose fields start at two spaces of indent.
    fn of(text: &'static str, header: &str) -> Option<Self> {
        if !header.ends_with(" = {") {
            return None;
        }
        let head_end = text.find(header)? + header.len() + 1;
        let tail_start = text.rfind("\n}")? + 1;
        let body = text.get(head_end..tail_start)?;
        let mut starts: Vec<usize> = Vec::new();
        let mut offset = 0;
        for line in body.split_inclusive('\n') {
            if is_field_start(line) {
                starts.push(offset);
            }
            offset += line.len();
        }
        let fields: Vec<Field> = starts
            .iter()
            .enumerate()
            .filter_map(|(position, start)| {
                let end = starts.get(position + 1).copied().unwrap_or(body.len());
                let field = body.get(*start..end)?;
                let name = field.trim_start().split(' ').next()?;
                Some(Field {
                    name,
                    text: field,
                    references: uses(field),
                })
            })
            .collect();
        if fields.is_empty() || starts.first() != Some(&0) {
            return None;
        }
        Some(Self {
            head: text.get(..head_end)?,
            fields,
            tail: text.get(tail_start..)?,
        })
    }
}

fn is_field_start(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("  ") else {
        return false;
    };
    let name_length = rest
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
        .count();
    name_length > 0
        && rest
            .get(name_length..)
            .is_some_and(|after| after.starts_with(" = "))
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
#[cfg(test)]
pub(crate) fn identifiers(text: &str) -> Vec<&str> {
    uses(text).into_iter().map(|(name, _field)| name).collect()
}

/// Every use of a variable in `text`, with the field when it is used as `name.field`.
fn uses(text: &str) -> Vec<Use<'_>> {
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
                    found.push((word, field_after(text, at)));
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

/// The field of a `.field` that directly follows `at`.
fn field_after(text: &str, at: usize) -> Option<&str> {
    let rest = text.get(at..)?.strip_prefix('.')?;
    let length = rest
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
        .count();
    let field = rest.get(..length)?;
    let starts_a_name = field
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_');
    starts_a_name.then_some(field)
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
