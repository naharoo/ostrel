//! Where the time of a window of calls goes: the CPU the node and Redis used, per thread of the node, and the
//! commands Redis ran, read from `/proc` and `INFO` and told per call.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crate::command_stats::CommandStats;

const MICROS_PER_SECOND: u64 = 1_000_000;
/// The first field of a stat line after its name is the state, the third field of the line; `utime` is the
/// fourteenth and `stime` the fifteenth.
const USER_AFTER_NAME: usize = 11;
const SYSTEM_AFTER_NAME: usize = 12;

/// Why the stat line of a thread is not one.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StatError {
    #[error("the stat line has no name in parentheses")]
    NoName,
    #[error(
        "the stat line has {found} fields after its name, and the system ticks are the thirteenth"
    )]
    TooFewFields { found: usize },
    #[error("`{text}` is not a count of ticks in the field {field}")]
    NotATickCount { field: &'static str, text: String },
}

/// Why two readings of CPU time cannot be told apart, or a count of ticks is not time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CpuError {
    #[error(
        "the user time is lower than in the earlier reading: the process restarted or was reset"
    )]
    User,
    #[error(
        "the system time is lower than in the earlier reading: the process restarted or was reset"
    )]
    System,
    #[error("the machine counts no ticks a second")]
    NoTicksPerSecond,
    #[error("the ticks are more microseconds than a count holds")]
    TooManyTicks,
}

/// Why the CPU report of Redis is not one.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RedisCpuError {
    #[error("the report has no `{0}` line")]
    Missing(&'static str),
    #[error("`{text}` of `{key}` is not a count")]
    NotACount { key: &'static str, text: String },
    #[error("`{text}` of `{key}` is not seconds with at most six digits after the point")]
    NotSeconds { key: &'static str, text: String },
}

/// Why a window cannot be told per call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WindowError {
    #[error("the window had no call to tell the cost of")]
    NoCalls,
    #[error("the window took no time")]
    NoTime,
    #[error("no call was in flight in the window")]
    NoneInFlight,
}

/// Why the threads of a process could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProcError {
    #[error("{what} could not be read: {reason}")]
    Unreadable { what: String, reason: String },
    #[error("the stat of thread {thread} is not readable: {error}")]
    Stat { thread: u32, error: StatError },
    #[error("the ticks a second of the machine are not known: {0}")]
    Ticks(String),
}

/// What a process used, in the clock ticks of the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuTicks {
    pub user: u64,
    pub system: u64,
}

/// What a process used, in microseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuMicros {
    pub user: u64,
    pub system: u64,
}

impl CpuMicros {
    /// User and system time together.
    #[must_use]
    pub fn total(self) -> u64 {
        self.user + self.system
    }

    /// What was used after `earlier` was read.
    pub fn since(self, earlier: Self) -> Result<Self, CpuError> {
        Ok(Self {
            user: self.user.checked_sub(earlier.user).ok_or(CpuError::User)?,
            system: self
                .system
                .checked_sub(earlier.system)
                .ok_or(CpuError::System)?,
        })
    }
}

/// A thread, as its stat line names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadStat {
    pub name: String,
    pub ticks: CpuTicks,
}

impl ThreadStat {
    /// The name and the ticks of the stat line of a process or a thread. The name may hold spaces and
    /// parentheses, so it ends at the last closing one.
    pub fn parse(line: &str) -> Result<Self, StatError> {
        let open = line.find('(').ok_or(StatError::NoName)?;
        let close = line.rfind(')').ok_or(StatError::NoName)?;
        let name = line.get(open + 1..close).ok_or(StatError::NoName)?;
        let fields: Vec<&str> = line
            .get(close + 1..)
            .unwrap_or("")
            .split_whitespace()
            .collect();
        let tick = |position: usize, field: &'static str| -> Result<u64, StatError> {
            let text = fields.get(position).ok_or(StatError::TooFewFields {
                found: fields.len(),
            })?;
            text.parse()
                .map_err(|_not_a_number| StatError::NotATickCount {
                    field,
                    text: (*text).to_owned(),
                })
        };
        Ok(Self {
            name: name.to_owned(),
            ticks: CpuTicks {
                user: tick(USER_AFTER_NAME, "utime")?,
                system: tick(SYSTEM_AFTER_NAME, "stime")?,
            },
        })
    }
}

/// `ticks` as microseconds, at `per_second` ticks a second.
pub fn micros_of_ticks(ticks: CpuTicks, per_second: u64) -> Result<CpuMicros, CpuError> {
    if per_second == 0 {
        return Err(CpuError::NoTicksPerSecond);
    }
    let convert = |count: u64| -> Result<u64, CpuError> {
        Ok(count
            .checked_mul(MICROS_PER_SECOND)
            .ok_or(CpuError::TooManyTicks)?
            / per_second)
    };
    Ok(CpuMicros {
        user: convert(ticks.user)?,
        system: convert(ticks.system)?,
    })
}

/// The CPU Redis has used since it started, from its `INFO cpu` (or `INFO`) report.
pub fn parse_redis_cpu(info: &str) -> Result<CpuMicros, RedisCpuError> {
    Ok(CpuMicros {
        user: seconds_of(info, "used_cpu_user")?,
        system: seconds_of(info, "used_cpu_sys")?,
    })
}

/// The network reads Redis has taken in since it started, from its `INFO stats` (or `INFO`) report.
pub fn parse_redis_reads(info: &str) -> Result<u64, RedisCpuError> {
    const KEY: &str = "total_reads_processed";
    let text = info
        .lines()
        .find_map(|line| line.trim().strip_prefix(KEY)?.strip_prefix(':'))
        .ok_or(RedisCpuError::Missing(KEY))?;
    text.parse()
        .map_err(|_not_a_count| RedisCpuError::NotACount {
            key: KEY,
            text: text.to_owned(),
        })
}

/// The connections Redis holds, from its `INFO clients` (or `INFO`) report.
pub fn parse_redis_clients(info: &str) -> Result<u64, RedisCpuError> {
    const KEY: &str = "connected_clients";
    let text = info
        .lines()
        .find_map(|line| line.trim().strip_prefix(KEY)?.strip_prefix(':'))
        .ok_or(RedisCpuError::Missing(KEY))?;
    text.parse()
        .map_err(|_not_a_count| RedisCpuError::NotACount {
            key: KEY,
            text: text.to_owned(),
        })
}

/// The connections Redis held at the end of a window.
pub fn clients_line(clients: u64) -> String {
    format!(
        "redis connected clients at the end of the window: {clients} (the connection of the reading itself included)"
    )
}

/// The lines of the section `name` of an `INFO` report, between its `# name` header and the next header.
pub fn section_of(report: &str, name: &str) -> Option<String> {
    let header = format!("# {name}");
    let mut lines = report.lines().skip_while(|line| *line != header);
    lines.next()?;
    Some(
        lines
            .take_while(|line| !line.starts_with('#'))
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// The reads of a window per call.
pub fn reads_line(reads: u64, calls: u64) -> Result<String, WindowError> {
    if calls == 0 {
        return Err(WindowError::NoCalls);
    }
    Ok(format!(
        "redis network reads per call: {:.2} (a read takes in one command or several the node sent together)",
        ratio(reads, calls)
    ))
}

fn seconds_of(info: &str, key: &'static str) -> Result<u64, RedisCpuError> {
    let text = info
        .lines()
        .find_map(|line| line.trim().strip_prefix(key)?.strip_prefix(':'))
        .ok_or(RedisCpuError::Missing(key))?;
    let not_seconds = || RedisCpuError::NotSeconds {
        key,
        text: text.to_owned(),
    };
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if fraction.len() > 6 || !fraction.bytes().all(|digit| digit.is_ascii_digit()) {
        return Err(not_seconds());
    }
    let whole: u64 = whole.parse().map_err(|_not_a_number| not_seconds())?;
    let padded = format!("{fraction:0<6}");
    let micros: u64 = padded.parse().map_err(|_not_a_number| not_seconds())?;
    whole
        .checked_mul(MICROS_PER_SECOND)
        .and_then(|seconds| seconds.checked_add(micros))
        .ok_or_else(not_seconds)
}

/// What each thread name used between two readings of a process's threads, the busiest name first. A thread
/// that began after the first reading counts from zero; one that ended before the second adds nothing, and a
/// name that used no CPU is not listed.
pub fn cpu_by_thread_name(
    before: &[(u32, ThreadStat)],
    after: &[(u32, ThreadStat)],
    per_second: u64,
) -> Result<Vec<(String, CpuMicros)>, CpuError> {
    let mut by_name: BTreeMap<String, CpuMicros> = BTreeMap::new();
    for (thread, now) in after {
        let earlier = before
            .iter()
            .find(|(id, _same_thread)| id == thread)
            .map_or(CpuTicks { user: 0, system: 0 }, |(_, stat)| stat.ticks);
        let ticks = CpuTicks {
            user: now
                .ticks
                .user
                .checked_sub(earlier.user)
                .ok_or(CpuError::User)?,
            system: now
                .ticks
                .system
                .checked_sub(earlier.system)
                .ok_or(CpuError::System)?,
        };
        let used = micros_of_ticks(ticks, per_second)?;
        let total = by_name
            .entry(now.name.clone())
            .or_insert(CpuMicros { user: 0, system: 0 });
        total.user += used.user;
        total.system += used.system;
    }
    let mut ordered: Vec<(String, CpuMicros)> = by_name
        .into_iter()
        .filter(|(_name, used)| used.total() > 0)
        .collect();
    ordered.sort_by_key(|(name, used)| (std::cmp::Reverse(used.total()), name.clone()));
    Ok(ordered)
}

/// The threads of the process whose task directory is `tasks`, by thread id.
pub fn threads_in(tasks: &Path) -> Result<Vec<(u32, ThreadStat)>, ProcError> {
    let unreadable = |what: &Path, error: &std::io::Error| ProcError::Unreadable {
        what: what.display().to_string(),
        reason: error.to_string(),
    };
    let mut threads = Vec::new();
    for entry in std::fs::read_dir(tasks).map_err(|error| unreadable(tasks, &error))? {
        let entry = entry.map_err(|error| unreadable(tasks, &error))?;
        let Ok(thread) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let path = entry.path().join("stat");
        let line = match std::fs::read_to_string(&path) {
            Ok(line) => line,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(unreadable(&path, &error)),
        };
        let stat = ThreadStat::parse(&line).map_err(|error| ProcError::Stat { thread, error })?;
        threads.push((thread, stat));
    }
    threads.sort_by_key(|(thread, _stat)| *thread);
    Ok(threads)
}

/// The threads of process `pid` now.
pub fn threads_of(pid: u32) -> Result<Vec<(u32, ThreadStat)>, ProcError> {
    threads_in(Path::new(&format!("/proc/{pid}/task")))
}

/// The clock ticks a second the machine counts process time in.
pub fn ticks_per_second() -> Result<u64, ProcError> {
    ticks_of(
        Command::new("getconf")
            .arg("CLK_TCK")
            .output()
            .map(|output| String::from_utf8_lossy(&output.stdout).into_owned()),
    )
}

/// The ticks a second from what `getconf CLK_TCK` answered, or why it did not.
pub fn ticks_of(answer: std::io::Result<String>) -> Result<u64, ProcError> {
    let text = answer.map_err(|error| ProcError::Ticks(format!("getconf did not run: {error}")))?;
    text.trim()
        .parse()
        .map_err(|_not_a_number| ProcError::Ticks(format!("getconf answered `{}`", text.trim())))
}

/// What a window of calls cost: the CPU the node and Redis used and the commands Redis ran in it.
#[derive(Debug, Clone)]
pub struct Window {
    pub calls: u64,
    pub wall: Duration,
    /// The CPUs the node is limited to.
    pub node_cpus: usize,
    pub node: CpuMicros,
    pub redis: CpuMicros,
    /// What Redis ran in the window, as `CommandStats::since` tells it.
    pub commands: CommandStats,
}

/// The calls, the time they took, the rate, and how long a call was in the system on average, which is the calls in
/// flight over the rate.
pub fn headline(calls: u64, wall: Duration, in_flight: usize) -> Result<String, WindowError> {
    micros_of_window(calls, wall)?;
    if in_flight == 0 {
        return Err(WindowError::NoneInFlight);
    }
    let rate = ratio(calls, 1) / wall.as_secs_f64();
    Ok(format!(
        "{calls} calls in {:.3} s with {in_flight} in flight: {rate:.1} calls/s, {:.3} ms in the system per call on average (calls in flight over the rate)",
        wall.as_secs_f64(),
        usize_as_f64(in_flight) / rate * 1_000.0,
    ))
}

impl Window {
    /// The calls, the time they took, the rate, and how long a call was in the system on average, which is the
    /// calls in flight over the rate.
    pub fn headline(&self, in_flight: usize) -> Result<String, WindowError> {
        headline(self.calls, self.wall, in_flight)
    }

    /// The window told per call, one line for the node, one for Redis, one for each command Redis ran with the
    /// slowest first, and one for the commands in all.
    pub fn report(&self) -> Result<Vec<String>, WindowError> {
        let wall_micros = micros_of_window(self.calls, self.wall)?;
        let per_call_ms = |micros: u64| ratio(micros, self.calls) / 1_000.0;
        let node_cores = ratio(self.node.total(), wall_micros);
        let redis_cores = ratio(self.redis.total(), wall_micros);
        let mut lines = vec![
            format!(
                "node cpu: {:.3} ms user + {:.3} ms system per call; {node_cores:.2} CPUs of its {} busy over the {:.3} s window ({:.0}%)",
                per_call_ms(self.node.user),
                per_call_ms(self.node.system),
                self.node_cpus,
                self.wall.as_secs_f64(),
                node_cores / usize_as_f64(self.node_cpus) * 100.0,
            ),
            format!(
                "redis cpu: {:.3} ms user + {:.3} ms system per call; {redis_cores:.2} CPUs busy over the window ({:.0}%)",
                per_call_ms(self.redis.user),
                per_call_ms(self.redis.system),
                redis_cores * 100.0,
            ),
        ];
        let mut ran: Vec<_> = self
            .commands
            .iter()
            .filter(|(_name, stat)| stat.calls > 0)
            .collect();
        ran.sort_by_key(|(name, stat)| (std::cmp::Reverse(stat.usec), *name));
        let mut in_all = 0;
        for (name, stat) in ran {
            in_all += stat.calls;
            lines.push(format!(
                "redis command {name}: {:.2} per call, {:.1} us of server time per call",
                ratio(stat.calls, self.calls),
                ratio(stat.usec, self.calls),
            ));
        }
        lines.push(format!(
            "redis commands counted per call: {:.2}, those a script runs included",
            ratio(in_all, self.calls),
        ));
        Ok(lines)
    }
}

/// The microseconds of a window that had calls and took time.
fn micros_of_window(calls: u64, wall: Duration) -> Result<u64, WindowError> {
    if calls == 0 {
        return Err(WindowError::NoCalls);
    }
    match u64::try_from(wall.as_micros()).unwrap_or(u64::MAX) {
        0 => Err(WindowError::NoTime),
        micros => Ok(micros),
    }
}

/// What each thread name of the node used, per call and in CPUs of the window.
pub fn thread_report(
    threads: &[(String, CpuMicros)],
    calls: u64,
    wall: Duration,
) -> Result<Vec<String>, WindowError> {
    let wall_micros = micros_of_window(calls, wall)?;
    Ok(threads
        .iter()
        .map(|(name, used)| {
            format!(
                "node threads named {name}: {:.3} ms per call, {:.2} CPUs",
                ratio(used.total(), calls) / 1_000.0,
                ratio(used.total(), wall_micros),
            )
        })
        .collect())
}

#[expect(
    clippy::cast_precision_loss,
    reason = "counts and microseconds far below 2^52 are exact as floats"
)]
fn ratio(numerator: u64, denominator: u64) -> f64 {
    numerator as f64 / denominator as f64
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a count of CPUs is exact as a float"
)]
fn usize_as_f64(count: usize) -> f64 {
    count as f64
}

#[cfg(test)]
#[path = "decomposition_test.rs"]
mod decomposition_test;
