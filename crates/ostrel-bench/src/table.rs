//! The table the harness prints, one row for each benchmark.

use std::time::Duration;

use crate::samples::{Aggregate, Row, Spread};

/// The table of benchmarks that ran several times: the lines of `notes` first, then a header, a rule and a line
/// for each benchmark, every number as `median [min-max]` over its runs.
pub fn render_runs(notes: &[String], rows: &[Aggregate]) -> String {
    let cells: Vec<[String; 7]> = rows.iter().map(run_cells_of).collect();
    let widths: Vec<usize> = (0..RUN_HEADER.len())
        .map(|column| {
            cells
                .iter()
                .filter_map(|row| row.get(column))
                .map(String::len)
                .chain(RUN_HEADER.get(column).map(|title| title.len()))
                .max()
                .unwrap_or(0)
        })
        .collect();
    let rule = widths
        .iter()
        .map(|width| "-".repeat(*width))
        .collect::<Vec<_>>()
        .join("-+-");
    let mut table = String::new();
    for note in notes {
        table.push_str(note);
        table.push('\n');
    }
    table.push_str(&line_of(&RUN_HEADER.map(str::to_owned), &widths));
    table.push('\n');
    table.push_str(&rule);
    table.push('\n');
    for row in &cells {
        table.push_str(&line_of(row, &widths));
        table.push('\n');
    }
    table
}

const RUN_HEADER: [&str; 7] = ["name", "runs", "n", "p50 ms", "p99 ms", "max ms", "rate /s"];

fn run_cells_of(row: &Aggregate) -> [String; 7] {
    [
        row.name.clone(),
        row.runs.to_string(),
        row.n.to_string(),
        millis_spread(&row.p50),
        millis_spread(&row.p99),
        millis_spread(&row.max),
        row.rate.as_ref().map_or_else(
            || "-".to_owned(),
            |rate| format!("{:.1} [{:.1}-{:.1}]", rate.median, rate.min, rate.max),
        ),
    ]
}

fn millis_spread(spread: &Spread<Duration>) -> String {
    format!(
        "{} [{}-{}]",
        millis(spread.median),
        millis(spread.min),
        millis(spread.max)
    )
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

fn line_of<const N: usize>(cells: &[String; N], widths: &[usize]) -> String {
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
