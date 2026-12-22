//! The table the harness prints, one row for each benchmark.

use std::time::Duration;

use crate::samples::{Aggregate, Spread};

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

/// For each row whose calls entered the nodes in turn and that has a rate: what entered the nodes in all, and what
/// entered each of `nodes` on average, with the extremes of the runs divided the same way. None for a rig of no node.
pub fn per_node_lines(rows: &[Aggregate], nodes: usize) -> Vec<String> {
    if nodes == 0 {
        return Vec::new();
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "a count of nodes is far below the 2^53 a float holds exactly"
    )]
    let nodes_f = nodes as f64;
    rows.iter()
        .filter_map(|row| {
            let rate = row.rate.as_ref().filter(|_rate| row.spread_over_nodes)?;
            Some(format!(
                "per node, over {nodes} nodes: {}: {:.1} /s entered in all [{:.1}-{:.1}], {:.1} /s entered at each [{:.1}-{:.1}]",
                row.name,
                rate.median,
                rate.min,
                rate.max,
                rate.median / nodes_f,
                rate.min / nodes_f,
                rate.max / nodes_f
            ))
        })
        .collect()
}

/// The notes above the table: the CPUs, and how many times each benchmark ran.
pub fn run_notes(cpu_line: &str, runs: usize) -> Vec<String> {
    vec![
        cpu_line.to_owned(),
        format!(
            "runs: {runs} of each benchmark, each on a rig of its own; every number is median [min-max] over them"
        ),
        "connections: measured once on each Backend whatever the runs, as a capacity and not a latency"
            .to_owned(),
    ]
}

/// The line that says which run of a benchmark starts.
pub fn progress_line(backend: &str, name: &str, run: usize, runs: usize) -> String {
    format!("[{backend}] {name}, run {run} of {runs} ...")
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

fn millis(duration: Duration) -> String {
    format!("{:.3}", duration.as_secs_f64() * 1000.0)
}

#[cfg(test)]
#[path = "table_test.rs"]
mod table_test;
