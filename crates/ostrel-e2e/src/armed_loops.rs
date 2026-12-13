//! Which housekeeping loops of a node are asleep, as the node tells the scenario that moves its clock.
//!
//! A scenario moves the clock of a node to make a loop pass, and must move it while that loop sleeps on its
//! wait: a loop that reads the clock after the move sets its next wait beyond it, and nothing moves the clock
//! again. The node answers an ask with, per loop, how often it went to sleep (its generation) and whether it
//! sleeps now, and with the tallies of the steps it counted; the answer is taken after the ask, and a move is
//! acknowledged after the clock noted the wake of the loops it reached, so a scenario that has seen a move
//! acknowledged reads every loop the move woke as awake, whether or not the loop has run again.

use std::collections::BTreeMap;

use ostrel_core::armed_waits::{Armed, Slot};
use ostrel_sdk::Wait;

/// Why a published file cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the line `{line}` of the published loops is no generation, no 0 or 1, no id, and a label")]
pub struct Unreadable {
    pub line: String,
}

/// The text a node publishes for `loops`: a line of generation, `1` if asleep and `0` if not, the id of the
/// instance (0 for a loop without instances) and the label.
pub fn encode(loops: &BTreeMap<Slot, Armed>) -> String {
    loops
        .iter()
        .map(|(slot, armed)| {
            format!(
                "{} {} {} {}\n",
                armed.generation,
                u8::from(armed.asleep),
                slot.id,
                slot.label
            )
        })
        .collect::<Vec<_>>()
        .concat()
}

/// The loops a published text holds.
pub fn decode(text: &str) -> Result<BTreeMap<Slot, Armed>, Unreadable> {
    text.lines()
        .map(|line| {
            decoded(line).ok_or_else(|| Unreadable {
                line: line.to_owned(),
            })
        })
        .collect()
}

fn decoded(line: &str) -> Option<(Slot, Armed)> {
    let mut parts = line.splitn(4, ' ');
    let generation = parts.next()?.parse().ok()?;
    let asleep = match parts.next()? {
        "1" => true,
        "0" => false,
        _ => return None,
    };
    let id = parts.next()?.parse().ok()?;
    let label = parts.next().filter(|label| !label.is_empty())?;
    Some((
        Slot {
            label: label.to_owned(),
            id,
        },
        Armed { generation, asleep },
    ))
}

/// What a node answers to an ask: the loops it announces and the tallies of the steps it counted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answer {
    pub loops: BTreeMap<Slot, Armed>,
    pub tallies: BTreeMap<String, u64>,
}

/// The text a node answers with: the lines of [`encode`], a line `# <count> <name>` for each tally and a last line
/// `end`, which tells a whole answer from one the connection cut short.
pub fn encode_answer(answer: &Answer) -> String {
    let tallies = answer
        .tallies
        .iter()
        .map(|(name, count)| format!("# {count} {name}\n"))
        .collect::<Vec<_>>()
        .concat();
    format!("{}{tallies}{END}\n", encode(&answer.loops))
}

/// The line that ends an answer.
const END: &str = "end";

/// The answer a text holds. A text that does not end with the last line is unreadable with no line.
pub fn decode_answer(text: &str) -> Result<Answer, Unreadable> {
    let mut answer = Answer::default();
    let mut lines = text.lines();
    loop {
        let Some(line) = lines.next() else {
            return Err(Unreadable {
                line: String::new(),
            });
        };
        if line == END {
            return match lines.next() {
                None => Ok(answer),
                Some(after) => Err(Unreadable {
                    line: after.to_owned(),
                }),
            };
        }
        if line.starts_with('#') {
            let (name, count) = tallied(line).ok_or_else(|| Unreadable {
                line: line.to_owned(),
            })?;
            answer.tallies.insert(name, count);
        } else {
            let (slot, armed) = decoded(line).ok_or_else(|| Unreadable {
                line: line.to_owned(),
            })?;
            answer.loops.insert(slot, armed);
        }
    }
}

fn tallied(line: &str) -> Option<(String, u64)> {
    let rest = line.strip_prefix("# ")?;
    let (count, name) = rest.split_once(' ')?;
    let name = Some(name).filter(|name| !name.is_empty())?;
    Some((name.to_owned(), count.parse().ok()?))
}

/// Whether the tally `name` of `answer` reached `count`; a tally nothing counted is zero.
pub fn tally_at_least(answer: &Answer, name: &str, count: u64) -> bool {
    answer.tallies.get(name).copied().unwrap_or(0) >= count
}

/// What one timer of the SDK of a process has done: how many waits of that name began, how many ran to their end
/// (a wait that was dropped is neither), and how many are asleep now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaitSeen {
    pub started: u64,
    pub ended: u64,
    pub asleep: usize,
}

impl WaitSeen {
    /// Whether a wait of the name began and none that began is still to be moved to its end by the clock's moves
    /// the scenario has yet to make unless one is asleep: the state a scenario that moved the clock waits for,
    /// which only its own next move changes.
    pub fn settled(&self) -> bool {
        self.started > 0 && (self.asleep > 0 || self.ended >= self.started)
    }
}

/// The tally an SDK source keeps of the waits of the name `wait` that began, and of those that ended.
pub fn wait_tally(wait: Wait, what: &str) -> String {
    format!("{wait}:{what}")
}

/// What the timer of the SDK named `wait` has done in the process that gave `answer`.
pub fn wait_seen(answer: &Answer, wait: Wait) -> WaitSeen {
    let tally = |what: &str| {
        answer
            .tallies
            .get(&wait_tally(wait, what))
            .copied()
            .unwrap_or(0)
    };
    WaitSeen {
        started: tally(STARTED),
        ended: tally(ENDED),
        asleep: answer
            .loops
            .iter()
            .filter(|(slot, armed)| slot.label == wait.as_str() && armed.asleep)
            .count(),
    }
}

/// The tally of the waits of an SDK timer that began.
pub const STARTED: &str = "started";
/// The tally of the waits of an SDK timer that ran to their end.
pub const ENDED: &str = "ended";

/// Whether the wake loop served or dropped, in all, at least `requested` of the requests registrations counted.
pub fn wakes_settled(answer: &Answer, requested: u64) -> bool {
    let tally = |name| answer.tallies.get(name).copied().unwrap_or(0);
    tally(ostrel_core::armed_waits::WAKES_SERVED) + tally(ostrel_core::armed_waits::WAKES_DROPPED)
        >= requested
}

/// The generation the loop `label` sleeps at, if it sleeps: when it has several live instances, if every one
/// sleeps, the earliest generation any of them sleeps at.
pub fn asleep_at(loops: &BTreeMap<Slot, Armed>, label: &str) -> Option<u64> {
    let live: Vec<&Armed> = loops
        .iter()
        .filter(|(slot, _armed)| slot.label == label)
        .map(|(_slot, armed)| armed)
        .collect();
    if live.is_empty() || live.iter().any(|armed| !armed.asleep) {
        return None;
    }
    live.iter().map(|armed| armed.generation).min()
}

/// The generation the loop `label` sleeps at, if every live instance of it sleeps and went to sleep after
/// generation `after`: the loop that was asleep at `after` was woken by a move, passed, and has read the clock
/// again.
pub fn asleep_after(loops: &BTreeMap<Slot, Armed>, label: &str, after: u64) -> Option<u64> {
    asleep_at(loops, label).filter(|generation| *generation > after)
}

/// The generation each live instance of the loop `kind` sleeps at, if there is one and every one sleeps and went to
/// sleep after the generation `after` holds for it (none for an instance that was not there then): a move that
/// reaches every instance is one none of them can miss, and a loop that is awake or has not slept again since the
/// last move is one it would miss. An instance is named `<label>#<id>`.
pub fn every_instance_asleep_after(
    loops: &BTreeMap<Slot, Armed>,
    kind: &str,
    after: &BTreeMap<String, u64>,
) -> Option<BTreeMap<String, u64>> {
    let prefix = format!("{kind}:");
    let instances: BTreeMap<String, u64> = loops
        .iter()
        .filter(|(slot, _armed)| slot.label.starts_with(&prefix))
        .map(|(slot, armed)| {
            let name = slot.to_string();
            let moved_at = after.get(&name).copied().unwrap_or(0);
            let sleeping_since = armed.asleep.then_some(armed.generation);
            (name, sleeping_since.filter(|at| *at > moved_at))
        })
        .map(|(name, at)| at.map(|at| (name, at)))
        .collect::<Option<_>>()?;
    (!instances.is_empty()).then_some(instances)
}

/// The generation each instance of the loop `kind` that `known` does not name sleeps at, if there is one and
/// every such instance sleeps: the instance a Session opened after `known` was read is armed, and a move
/// that lands before it is one it would miss. The instances `known` names are not looked at, whether they
/// live still or ended.
pub fn fresh_instances_asleep(
    loops: &BTreeMap<Slot, Armed>,
    kind: &str,
    known: &BTreeMap<String, u64>,
) -> Option<BTreeMap<String, u64>> {
    let prefix = format!("{kind}:");
    let fresh: BTreeMap<String, Armed> = loops
        .iter()
        .filter(|(slot, _armed)| slot.label.starts_with(&prefix))
        .map(|(slot, armed)| (slot.to_string(), *armed))
        .filter(|(name, _armed)| !known.contains_key(name))
        .collect();
    fresh
        .values()
        .all(|armed| armed.asleep)
        .then(|| {
            fresh
                .into_iter()
                .map(|(name, armed)| (name, armed.generation))
                .collect::<BTreeMap<_, _>>()
        })
        .filter(|fresh| !fresh.is_empty())
}

/// How many instances of the loop `kind` are live, if every one of them sleeps (none is a count of zero): a node
/// that holds none has nothing a move could miss, and a node that holds one awake has.
pub fn instances_all_asleep(loops: &BTreeMap<Slot, Armed>, kind: &str) -> Option<usize> {
    let prefix = format!("{kind}:");
    let live: Vec<&Armed> = loops
        .iter()
        .filter(|(slot, _armed)| slot.label.starts_with(&prefix))
        .map(|(_slot, armed)| armed)
        .collect();
    live.iter().all(|armed| armed.asleep).then_some(live.len())
}

/// The generation each instance of the loop `label` sleeps at, if there are exactly `count` of them and every one
/// sleeps and went to sleep after the generation `after` holds for it: as [`every_instance_asleep_after`] for the
/// instances of one label, where a missing instance (a duplicate whose sleep is not armed yet) is not "every".
pub fn exactly_asleep_after(
    loops: &BTreeMap<Slot, Armed>,
    label: &str,
    count: usize,
    after: &BTreeMap<String, u64>,
) -> Option<BTreeMap<String, u64>> {
    let instances: BTreeMap<String, u64> = loops
        .iter()
        .filter(|(slot, _armed)| slot.label == label)
        .map(|(slot, armed)| {
            let name = slot.to_string();
            let moved_at = after.get(&name).copied().unwrap_or(0);
            let sleeping_since = armed.asleep.then_some(armed.generation);
            (name, sleeping_since.filter(|at| *at > moved_at))
        })
        .map(|(name, at)| at.map(|at| (name, at)))
        .collect::<Option<_>>()?;
    (instances.len() == count).then_some(instances)
}

/// Whether each live instance of the loop `label` sleeps on its wait now, in the order of their ids.
pub fn sleeps_of(loops: &BTreeMap<Slot, Armed>, label: &str) -> Vec<bool> {
    loops
        .iter()
        .filter(|(slot, _armed)| slot.label == label)
        .map(|(_slot, armed)| armed.asleep)
        .collect()
}

/// Whether exactly `count` instances of the loop `label` are alive, asleep or not.
pub fn exactly_present(loops: &BTreeMap<Slot, Armed>, label: &str, count: usize) -> bool {
    loops.keys().filter(|slot| slot.label == label).count() == count
}

#[cfg(test)]
#[path = "armed_loops_test.rs"]
mod armed_loops_test;
