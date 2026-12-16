//! The plain columns of the `table` output.

use ostrel_config::{ConfigDuration, format_duration};
use serde_json::Value;

use super::time::rfc3339;
use crate::terminal;

/// How a column shows what it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cell {
    Text,
    /// Microseconds since the Unix epoch, as RFC 3339 in UTC.
    Time,
    /// Microseconds, in the unit suffixes the config uses.
    Duration,
    /// An array of strings, joined by commas.
    List,
}

/// One column: its header, the member it reads (`a.b` reaches into `a`) and how it shows it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Column {
    header: &'static str,
    field: &'static str,
    cell: Cell,
}

impl Column {
    pub(crate) const fn text(header: &'static str, field: &'static str) -> Self {
        Self {
            header,
            field,
            cell: Cell::Text,
        }
    }

    pub(crate) const fn time(header: &'static str, field: &'static str) -> Self {
        Self {
            header,
            field,
            cell: Cell::Time,
        }
    }

    pub(crate) const fn duration(header: &'static str, field: &'static str) -> Self {
        Self {
            header,
            field,
            cell: Cell::Duration,
        }
    }

    pub(crate) const fn list(header: &'static str, field: &'static str) -> Self {
        Self {
            header,
            field,
            cell: Cell::List,
        }
    }
}

const EMPTY: &str = "-";

/// A header line and a line per item, the columns as wide as their widest cell.
pub(crate) fn rows(columns: &[Column], items: &[Value]) -> String {
    let mut lines: Vec<Vec<String>> = vec![columns.iter().map(|c| c.header.to_owned()).collect()];
    lines.extend(items.iter().map(|item| {
        columns
            .iter()
            .map(|column| cell_text(column.cell, lookup(item, column.field)))
            .collect()
    }));
    aligned(&lines)
}

/// One line per member of an object, a time or a duration written as such by the name it has.
pub(crate) fn detail(value: &Value) -> String {
    let Value::Object(members) = value else {
        return format!("{}\n", terminal::json_text(value, false));
    };
    let lines: Vec<Vec<String>> = members
        .iter()
        .map(|(name, member)| {
            let cell = if name.ends_with("UnixUs") {
                Cell::Time
            } else if name.ends_with("Us") {
                Cell::Duration
            } else {
                Cell::Text
            };
            vec![terminal::safe(name), cell_text(cell, Some(member))]
        })
        .collect();
    aligned(&lines)
}

fn aligned(lines: &[Vec<String>]) -> String {
    let columns = lines.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..columns)
        .map(|at| {
            lines
                .iter()
                .filter_map(|line| line.get(at))
                .map(|cell| cell.chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut out = String::new();
    for line in lines {
        let padded: Vec<String> = line
            .iter()
            .zip(&widths)
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect();
        out.push_str(padded.join("  ").trim_end());
        out.push('\n');
    }
    out
}

fn lookup<'v>(item: &'v Value, field: &str) -> Option<&'v Value> {
    field
        .split('.')
        .try_fold(item, |value, name| value.get(name))
}

fn cell_text(cell: Cell, value: Option<&Value>) -> String {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return EMPTY.to_owned();
    };
    match cell {
        Cell::Text => plain(value),
        Cell::Time => value.as_i64().map_or_else(|| plain(value), rfc3339),
        Cell::Duration => value.as_u64().map_or_else(
            || plain(value),
            |micros| format_duration(ConfigDuration::from_millis(micros / 1_000)),
        ),
        Cell::List => match value.as_array() {
            Some(items) if items.is_empty() => EMPTY.to_owned(),
            Some(items) => items.iter().map(plain).collect::<Vec<_>>().join(","),
            None => plain(value),
        },
    }
}

fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => terminal::safe(text),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_) => {
            terminal::json_text(value, false)
        }
    }
}

#[cfg(test)]
#[path = "table_test.rs"]
mod table_test;
