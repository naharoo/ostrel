//! The count of the connections the harness holds on each node, against what each node's `/metrics` says it holds.

use std::time::Duration;

use ostrel_e2e::metrics;

/// What one node was asked of: the connections the harness holds on it, and how many more than before it reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tally {
    pub node: String,
    pub opened: u64,
    pub reported: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub agrees: bool,
    pub lines: Vec<String>,
}

/// The connections `listener` has open, from the text of a node's `/metrics`.
pub fn open_connections(metrics_text: &str, listener: &str) -> Option<u64> {
    let samples = metrics::parse(metrics_text);
    let mut matching = samples.iter().filter(|sample| {
        sample.name == "ostrel_connections" && sample.label("listener") == Some(listener)
    });
    let first = matching.next()?;
    let total = matching.fold(first.value, |total, sample| total + sample.value);
    format!("{total:.0}").parse().ok()
}

/// The tally of each node: the connections the harness holds on it, and the increase of its gauge between `before`
/// the connections were opened and `after`. A gauge that went down reports none, which `cross_check` then calls a
/// disagreement.
pub fn tallies_of(nodes: &[String], opened: &[u64], before: &[u64], after: &[u64]) -> Vec<Tally> {
    nodes
        .iter()
        .zip(opened)
        .zip(before.iter().zip(after))
        .map(|((node, opened), (before, after))| Tally {
            node: node.clone(),
            opened: *opened,
            reported: after.saturating_sub(*before),
        })
        .collect()
}

/// The count `read` gives once it has reached `expected`, or the last it gave after `reads` reads, `pace` apart: a
/// node that never reaches it is reported as disagreeing, not waited for.
pub async fn count_when_settled<Failure>(
    reads: usize,
    pace: Duration,
    expected: u64,
    mut read: impl AsyncFnMut() -> Result<u64, Failure>,
) -> Result<u64, Failure> {
    let mut counted = read().await?;
    for _read in 1..reads {
        if counted == expected {
            break;
        }
        tokio::time::sleep(pace).await;
        counted = read().await?;
    }
    Ok(counted)
}

/// One line for each node and a closing line: where a node's count is not the harness's, the line says
/// `DISAGREE` and by how much, and the report does not agree.
pub fn cross_check(tallies: &[Tally]) -> Report {
    let mut lines = Vec::with_capacity(tallies.len() + 1);
    for tally in tallies {
        let Tally {
            node,
            opened,
            reported,
        } = tally;
        let verdict = match reported.cmp(opened) {
            std::cmp::Ordering::Equal => "agree".to_owned(),
            std::cmp::Ordering::Less => {
                format!("DISAGREE, the node counts {} fewer", opened - reported)
            }
            std::cmp::Ordering::Greater => {
                format!("DISAGREE, the node counts {} more", reported - opened)
            }
        };
        lines.push(format!(
            "connections cross-check, node {node}: opened {opened}, /metrics {reported}: {verdict}"
        ));
    }
    let opened: u64 = tallies.iter().map(|tally| tally.opened).sum();
    let reported: u64 = tallies.iter().map(|tally| tally.reported).sum();
    let disagreeing = tallies
        .iter()
        .filter(|tally| tally.opened != tally.reported)
        .count();
    let verdict = match disagreeing {
        0 => "agree".to_owned(),
        1 => "DISAGREE on 1 node".to_owned(),
        many => format!("DISAGREE on {many} nodes"),
    };
    lines.push(format!(
        "connections cross-check over {} nodes: opened {opened}, /metrics {reported}: {verdict}",
        tallies.len()
    ));
    Report {
        agrees: disagreeing == 0,
        lines,
    }
}

#[cfg(test)]
#[path = "connection_check_test.rs"]
mod connection_check_test;
