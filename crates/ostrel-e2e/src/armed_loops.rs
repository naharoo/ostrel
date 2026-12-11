//! Which housekeeping loops of a node are asleep, as the node tells the scenario that moves its clock.
//!
//! A scenario moves the clock of a node to make a loop pass, and must move it while that loop sleeps on its
//! wait: a loop that reads the clock after the move sets its next wait beyond it, and nothing moves the clock
//! again. The node publishes, per loop, how often it went to sleep (its generation) and whether it sleeps now;
//! the file is written after each move is adopted and before it is acknowledged, so a scenario that has seen a
//! move acknowledged reads every loop the move woke as awake, whether or not the loop has run again.

use std::collections::BTreeMap;

use ostrel_core::armed_waits::Armed;

/// Why a published file cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the line `{line}` of the published loops is no generation, no 0 or 1, and a label")]
pub struct Unreadable {
    pub line: String,
}

/// The text a node publishes for `loops`: a line of generation, `1` if asleep and `0` if not, and the label.
pub fn encode(loops: &BTreeMap<String, Armed>) -> String {
    loops
        .iter()
        .map(|(label, armed)| format!("{} {} {label}\n", armed.generation, u8::from(armed.asleep)))
        .collect::<Vec<_>>()
        .concat()
}

/// The loops a published text holds.
pub fn decode(text: &str) -> Result<BTreeMap<String, Armed>, Unreadable> {
    text.lines()
        .map(|line| {
            decoded(line).ok_or_else(|| Unreadable {
                line: line.to_owned(),
            })
        })
        .collect()
}

fn decoded(line: &str) -> Option<(String, Armed)> {
    let mut parts = line.splitn(3, ' ');
    let generation = parts.next()?.parse().ok()?;
    let asleep = match parts.next()? {
        "1" => true,
        "0" => false,
        _ => return None,
    };
    let label = parts.next().filter(|label| !label.is_empty())?;
    Some((label.to_owned(), Armed { generation, asleep }))
}

/// The generation the loop `label` sleeps at, if it sleeps.
pub fn asleep_at(loops: &BTreeMap<String, Armed>, label: &str) -> Option<u64> {
    loops
        .get(label)
        .filter(|armed| armed.asleep)
        .map(|armed| armed.generation)
}

/// The generation the loop `label` sleeps at, if it sleeps and went to sleep after generation `after`: the
/// loop that was asleep at `after` was woken by a move, passed, and has read the clock again.
pub fn asleep_after(loops: &BTreeMap<String, Armed>, label: &str, after: u64) -> Option<u64> {
    asleep_at(loops, label).filter(|generation| *generation > after)
}

/// The generation each live instance of the loop `kind` sleeps at, if there is one and every one sleeps and went to
/// sleep after the generation `after` holds for it (none for an instance that was not there then): a move that
/// reaches every instance is one none of them can miss, and a loop that is awake or has not slept again since the
/// last move is one it would miss.
pub fn every_instance_asleep_after(
    loops: &BTreeMap<String, Armed>,
    kind: &str,
    after: &BTreeMap<String, u64>,
) -> Option<BTreeMap<String, u64>> {
    let prefix = format!("{kind}:");
    let instances: BTreeMap<String, u64> = loops
        .iter()
        .filter(|(label, _armed)| label.starts_with(&prefix))
        .map(|(label, armed)| {
            let moved_at = after.get(label).copied().unwrap_or(0);
            let sleeping_since = armed.asleep.then_some(armed.generation);
            (label.clone(), sleeping_since.filter(|at| *at > moved_at))
        })
        .map(|(label, at)| at.map(|at| (label, at)))
        .collect::<Option<_>>()?;
    (!instances.is_empty()).then_some(instances)
}

#[cfg(test)]
#[path = "armed_loops_test.rs"]
mod armed_loops_test;
