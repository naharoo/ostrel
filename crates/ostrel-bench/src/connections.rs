//! The pure parts of the connections benchmark: the steps, the facts read from a node's process, what bounded
//! the count, which calls were still open when memory was read and the summary of the runs.

use std::collections::BTreeMap;
use std::future::Future;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::time::Duration;

use ostrel_config::CapsConfig;
use ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode;
use tokio::task::{JoinError, JoinSet};
use tokio::time::Instant;

use crate::refusal::Refused;

/// Why a fact of a process could not be read from what the machine reports.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FactsError {
    #[error("the status has no VmRSS line")]
    NoResidentLine,
    #[error("the VmRSS line `{0}` is not a number of kB")]
    BadResidentLine(String),
    #[error("the limits have no `Max open files` line")]
    NoOpenFilesLine,
    #[error("the `Max open files` line `{0}` has no soft and hard limit")]
    BadOpenFilesLine(String),
}

/// The open files a process may have: a limit of `None` is unlimited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenFiles {
    pub soft: Option<u64>,
    pub hard: Option<u64>,
}

/// What bounded the connections a node held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bound {
    HarnessFileDescriptors,
    MachineFileTable,
    HarnessPorts,
    HarnessToken,
    NodeFileDescriptors { open: u64, limit: u64 },
    Node(String),
}

/// Calls that ended before they were released, with the same reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lost {
    pub reason: String,
    pub count: usize,
}

/// What reading the stream of a held call, after its call was released, showed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamRead {
    Final(OutcomeCode),
    Closed,
    Failed(String),
    /// Nothing came within the bound of the wait.
    Silent,
}

/// What the stream of a held call proves about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Held,
    Lost(String),
    Unconfirmed,
}

/// A call was held when its own stream delivered the `OK` result after the release; any other result or the end
/// of the stream is a call lost, with its reason, and a stream that said nothing is neither.
pub fn verdict_of(read: &StreamRead) -> Verdict {
    match read {
        StreamRead::Final(OutcomeCode::Ok) => Verdict::Held,
        StreamRead::Final(outcome) => Verdict::Lost(outcome.as_str_name().to_owned()),
        StreamRead::Closed => Verdict::Lost("stream closed before its result".to_owned()),
        StreamRead::Failed(text) => Verdict::Lost(format!("stream failed: {text}")),
        StreamRead::Silent => Verdict::Unconfirmed,
    }
}

/// How long every stream still silent may stay so after the last verdict anywhere before the run closes with them
/// unconfirmed: a node that completes the calls slowly keeps delivering within it, so only a stream that nothing is
/// coming for is left behind.
pub const SETTLE_HORIZON: Duration = Duration::from_mins(5);

/// The verdict of every read, as each ends. The wait closes once no verdict has come for `horizon`, or `cap` after it
/// began, whichever is first; the reads still open then are unconfirmed.
pub async fn verdicts_of_reads<Read>(
    reads: Vec<Read>,
    horizon: Duration,
    cap: Duration,
) -> Result<Vec<Verdict>, JoinError>
where
    Read: Future<Output = StreamRead> + Send + 'static,
{
    let asked = reads.len();
    let mut reading = JoinSet::new();
    for read in reads {
        reading.spawn(async move { verdict_of(&read.await) });
    }
    let began = Instant::now();
    let capped = began + cap;
    let mut last_verdict = began;
    let mut verdicts = Vec::with_capacity(asked);
    loop {
        let closes = (last_verdict + horizon).min(capped);
        tokio::select! {
            biased;
            done = reading.join_next() => match done {
                Some(done) => {
                    verdicts.push(done?);
                    last_verdict = Instant::now();
                }
                None => break,
            },
            () = tokio::time::sleep_until(closes) => {
                verdicts.resize(asked, Verdict::Unconfirmed);
                break;
            }
        }
    }
    Ok(verdicts)
}

/// How the held calls of a run ended up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tally {
    pub held: usize,
    pub lost: Vec<Lost>,
    pub unconfirmed: usize,
}

/// How many calls were held, how many were lost for each reason, in the order of the reasons, and how many are
/// unconfirmed.
pub fn tally(verdicts: &[Verdict]) -> Tally {
    let mut held = 0;
    let mut unconfirmed = 0;
    let mut ended: BTreeMap<&str, usize> = BTreeMap::new();
    for verdict in verdicts {
        match verdict {
            Verdict::Held => held += 1,
            Verdict::Unconfirmed => unconfirmed += 1,
            Verdict::Lost(reason) => *ended.entry(reason).or_default() += 1,
        }
    }
    let lost = ended
        .into_iter()
        .map(|(reason, count)| Lost {
            reason: reason.to_owned(),
            count,
        })
        .collect();
    Tally {
        held,
        lost,
        unconfirmed,
    }
}

/// The capacities of the Responders that together give a credit to each of `asked` calls: a session holds at most
/// `caps.max_capacity_per_session`.
pub fn responder_capacities(asked: usize) -> Vec<u32> {
    let session = usize::try_from(CapsConfig::default().max_capacity_per_session)
        .unwrap_or(usize::MAX)
        .max(1);
    let mut left = asked;
    let mut capacities = Vec::new();
    while left > 0 {
        let capacity = left.min(session);
        capacities.push(u32::try_from(capacity).unwrap_or(u32::MAX));
        left -= capacity;
    }
    capacities
}

/// What one run held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub asked: usize,
    /// The calls the node accepted.
    pub opened: usize,
    /// The calls whose own stream delivered the `OK` result after the release that followed the memory read.
    pub held: usize,
    pub lost: Vec<Lost>,
    /// The calls whose stream said nothing within the bound.
    pub unconfirmed: usize,
    /// The node's resident memory before the first open.
    pub resident_before_bytes: u64,
    /// The node's resident memory when the memory was read, with every call held at the gate.
    pub resident_bytes: u64,
    pub bound: Option<Bound>,
}

/// The line that tells what a run of the connections benchmark held.
pub fn capacity_line(held: &Held) -> String {
    let stopped = held.bound.as_ref().map_or_else(
        || {
            if held.held == held.asked {
                "nothing, the count asked was held".to_owned()
            } else {
                format!(
                    "nothing refused an open: {} of {} were opened and {} stayed live",
                    held.opened, held.asked, held.held
                )
            }
        },
        ToString::to_string,
    );
    let mut told = Vec::new();
    if !held.lost.is_empty() {
        let total: usize = held.lost.iter().map(|lost| lost.count).sum();
        let reasons = held
            .lost
            .iter()
            .map(|lost| format!("{} {}", lost.reason, lost.count))
            .collect::<Vec<_>>()
            .join(", ");
        told.push(format!("{total} lost: {reasons}"));
    }
    if held.unconfirmed > 0 {
        told.push(format!("{} unconfirmed", held.unconfirmed));
    }
    let lost = if told.is_empty() {
        String::new()
    } else {
        format!(" of {} opened ({})", held.opened, told.join("; "))
    };
    format!(
        "connections: asked {}, held {}{lost}, {}; measured once, as a capacity and not a latency, so it has no spread; stopped by: {stopped}",
        held.asked,
        held.held,
        resident_text(held),
    )
}

/// The memory before the first open and at the read, their difference and what each held connection accounts for
/// of it.
fn resident_text(held: &Held) -> String {
    let before = mebibytes(held.resident_before_bytes);
    let after = mebibytes(held.resident_bytes);
    let per_held = match held.held {
        0 => "none held to divide it by".to_owned(),
        count => format!(
            "{:+.1} KiB per held connection",
            (after - before) * 1024.0 / usize_as_f64(count)
        ),
    };
    format!(
        "node resident {before:.1} MiB before the first open, {after:.1} MiB at the memory read, a difference of {:+.1} MiB, {per_held}",
        after - before
    )
}

/// The limits of open files of the harness and of the node, with the files they were read from.
pub fn limits_line(harness: OpenFiles, node: OpenFiles, node_pid: u32) -> String {
    let told =
        |limits: OpenFiles| format!("{}/{}", limit_text(limits.soft), limit_text(limits.hard));
    format!(
        "open files limits, soft/hard: harness {} (read from /proc/self/limits), node {} (read from /proc/{node_pid}/limits)",
        told(harness),
        told(node)
    )
}

/// How many of the held calls had delivered their result when `elapsed` had passed since the gate was released.
pub fn arrivals_line(elapsed: Duration, delivered: usize, asked: usize) -> String {
    format!(
        "{:.1} s after the release: {delivered} of {asked} held calls delivered their result",
        elapsed.as_secs_f64()
    )
}

fn limit_text(limit: Option<u64>) -> String {
    limit.map_or_else(|| "unlimited".to_owned(), |limit| limit.to_string())
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a count of connections is exact as a float"
)]
fn usize_as_f64(count: usize) -> f64 {
    count as f64
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a resident size far below 2^52 bytes is exact as a float"
)]
fn mebibytes(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

/// How many connections are opened at once: a batch is awaited as a whole before the next begins.
pub const BATCH: NonZeroUsize = match NonZeroUsize::new(100) {
    Some(size) => size,
    None => NonZeroUsize::MIN,
};

/// How long the access token the harness holds is valid: the default `token_ttl` of a node.
pub const TOKEN_LIFE: Duration = Duration::from_mins(15);

/// The deadline of a held call and the op timeout the harness gives a node on Redis, which is the longest a caller
/// can give a call. A held call lives from its open to the release after the memory read, minutes into a run the
/// harness ends within the hour. It cannot be longer: the contracts' idempotency window is an hour and a node
/// refuses a contract whose window is shorter than the timeout.
pub const HELD_CALL_TIMEOUT: Duration = Duration::from_hours(1);

/// How close to its file limit a node counts as at it: its own listeners, the Backend connection and the logs
/// hold files besides the connections.
const NODE_FILE_SLACK: u64 = 16;

/// The index ranges of the connections to open together, in order, each `size` long and the last what is left of
/// `asked`.
pub fn batches(asked: usize, size: NonZeroUsize) -> Vec<Range<usize>> {
    (0..asked.div_ceil(size.get()))
        .map(|batch| {
            let start = batch * size.get();
            start..start.saturating_add(size.get()).min(asked)
        })
        .collect()
}

/// Whether a token of the age `age` of a life of `life` is to be replaced: at half its life or later, so that no
/// connection is opened with a token about to expire.
pub fn token_refresh_due(age: Duration, life: Duration) -> bool {
    age.checked_mul(2).is_none_or(|doubled| doubled >= life)
}

/// The resident memory in bytes the status text of a process reports.
pub fn resident_bytes_of_status(status: &str) -> Result<u64, FactsError> {
    let rest = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))
        .ok_or(FactsError::NoResidentLine)?
        .trim();
    let kilobytes = rest
        .strip_suffix(" kB")
        .and_then(|number| number.trim().parse::<u64>().ok())
        .ok_or_else(|| FactsError::BadResidentLine(rest.to_owned()))?;
    Ok(kilobytes * 1024)
}

/// The limit of open files the limits text of a process reports.
pub fn open_files_of_limits(limits: &str) -> Result<OpenFiles, FactsError> {
    let (line, rest) = limits
        .lines()
        .find_map(|line| Some((line, line.strip_prefix("Max open files")?)))
        .ok_or(FactsError::NoOpenFilesLine)?;
    let bad = || FactsError::BadOpenFilesLine(line.trim_end().to_owned());
    let mut numbers = rest.split_whitespace();
    let mut limit = || -> Result<Option<u64>, FactsError> {
        match numbers.next().ok_or_else(bad)? {
            "unlimited" => Ok(None),
            number => number
                .parse::<u64>()
                .map(Some)
                .map_err(|_not_a_number| bad()),
        }
    };
    Ok(OpenFiles {
        soft: limit()?,
        hard: limit()?,
    })
}

/// What bounded the count, from the refusal and the node's open files and soft limit. The errors of the harness's
/// own operating system come first, then a refusal of the access token the harness presented, then the node's
/// files.
pub fn classify(refused: &Refused, node_open: u64, node_limit: Option<u64>) -> Bound {
    match (refused.os_error, node_limit) {
        (Some(EMFILE), _) => Bound::HarnessFileDescriptors,
        (Some(ENFILE), _) => Bound::MachineFileTable,
        (Some(EADDRNOTAVAIL), _) => Bound::HarnessPorts,
        _unbound if refused.unauthenticated => Bound::HarnessToken,
        (_, Some(limit)) if node_open + NODE_FILE_SLACK >= limit => Bound::NodeFileDescriptors {
            open: node_open,
            limit,
        },
        _else => Bound::Node(refused.text.clone()),
    }
}

const ENFILE: i32 = 23;
const EMFILE: i32 = 24;
const EADDRNOTAVAIL: i32 = 99;

impl std::fmt::Display for Bound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::HarnessFileDescriptors => f.write_str(
                "the harness ran out of file descriptors: a limit of the harness process, not of the node",
            ),
            Self::MachineFileTable => f.write_str(
                "the machine's table of open files is full: a limit of the machine, not of the node",
            ),
            Self::HarnessPorts => f.write_str(
                "the harness ran out of local ports to connect from: a limit of the machine, not of the node",
            ),
            Self::HarnessToken => f.write_str(
                "the node answered UNAUTHENTICATED to the access token the harness presented: the harness's own token, not a refusal of the node",
            ),
            Self::NodeFileDescriptors { open, limit } => write!(
                f,
                "the node holds {open} of the {limit} files its process may open: a limit set on the process, not a refusal of the node"
            ),
            Self::Node(text) => write!(f, "the node refused: {text}"),
        }
    }
}

#[cfg(test)]
#[path = "connections_test.rs"]
mod connections_test;
