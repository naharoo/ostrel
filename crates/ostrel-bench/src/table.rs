//! The table the harness prints, one row for each benchmark.

use std::time::Duration;

use crate::samples::{Aggregate, Row};

/// The table of benchmarks that ran several times: the lines of `notes` first, then a header, a rule and a line
/// for each benchmark, every number as `median [min-max]` over its runs.
pub fn render_runs(_notes: &[String], _rows: &[Aggregate]) -> String {
    String::new()
}

const HEADER: [&str; 6] = ["name", "n", "p50 ms", "p99 ms", "max ms", "rate /s"];

/// The rows as text: a header, a rule and a line each, every column as wide as its widest cell, the name to
/// the left and the numbers to the right.
pub fn render(rows: &[Row]) -> String {
    let cells: Vec<[String; 6]> = rows.iter().map(cells_of).collect();
    let widths: Vec<usize> = (0..HEADER.len())
        .map(|column| {
            cells
                .iter()
                .filter_map(|row| row.get(column))
                .map(String::len)
                .chain(HEADER.get(column).map(|title| title.len()))
                .max()
                .unwrap_or(0)
        })
        .collect();
    let header = HEADER.map(str::to_owned);
    let rule = widths
        .iter()
        .map(|width| "-".repeat(*width))
        .collect::<Vec<_>>()
        .join("-+-");
    let mut table = format!("{}\n{rule}\n", line_of(&header, &widths));
    for row in &cells {
        table.push_str(&line_of(row, &widths));
        table.push('\n');
    }
    table
}

fn line_of(cells: &[String; 6], widths: &[usize]) -> String {
    cells
        .iter()
        .zip(widths)
        .enumerate()
        .map(|(column, (cell, width))| {
            if column == 0 {
                format!("{cell:<width$}")
            } else {
                format!("{cell:>width$}")
            }
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

fn cells_of(row: &Row) -> [String; 6] {
    [
        row.name.clone(),
        row.n.to_string(),
        millis(row.p50),
        millis(row.p99),
        millis(row.max),
        row.rate
            .map_or_else(|| "-".to_owned(), |rate| format!("{rate:.1}")),
    ]
}

fn millis(duration: Duration) -> String {
    format!("{:.3}", duration.as_secs_f64() * 1000.0)
}

#[cfg(test)]
#[path = "table_test.rs"]
mod table_test;
