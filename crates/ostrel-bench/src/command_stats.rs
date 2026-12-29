//! The command counters of a Redis, read from its `INFO commandstats` report, so a run can say how many scripts
//! the server ran and for how long.

use std::collections::BTreeMap;

const LINE_PREFIX: &str = "cmdstat_";

/// Why a report or a difference of two reports is not one.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CommandStatsError {
    #[error("`{0}` is not a command line of a commandstats report")]
    Malformed(String),
    #[error(
        "the counters of `{0}` are lower than in the earlier report: the server restarted or was reset"
    )]
    WentBack(String),
}

/// What one command did: how often it ran and the microseconds it took in all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandStat {
    pub calls: u64,
    pub usec: u64,
}

/// What the scripts of a window ran: how many started, how many commands they ran and how long they took.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptFigures {
    /// How many scripts were started (`EVALSHA` and `EVAL`).
    pub scripts: u64,
    /// How many commands ran besides the starts of scripts and the `INFO` that read the counters.
    pub commands: u64,
    /// The microseconds the scripts took in all, the commands they ran included.
    pub script_usec: u64,
}

const NEVER: CommandStat = CommandStat { calls: 0, usec: 0 };

/// The counters of every command a report names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandStats(BTreeMap<String, CommandStat>);

impl CommandStats {
    /// The counters of `report`, as `INFO commandstats` prints them; its header and blank lines are skipped.
    pub fn parse(report: &str) -> Result<Self, CommandStatsError> {
        let mut commands = BTreeMap::new();
        for line in report.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let malformed = || CommandStatsError::Malformed(line.to_owned());
            let (name, fields) = line
                .strip_prefix(LINE_PREFIX)
                .and_then(|rest| rest.split_once(':'))
                .ok_or_else(malformed)?;
            let calls = field(fields, "calls").ok_or_else(malformed)?;
            let usec = field(fields, "usec").ok_or_else(malformed)?;
            commands.insert(name.to_owned(), CommandStat { calls, usec });
        }
        Ok(Self(commands))
    }

    /// The counters of several servers taken together, command by command.
    #[must_use]
    pub fn sum(servers: &[Self]) -> Self {
        let mut commands: BTreeMap<String, CommandStat> = BTreeMap::new();
        for (name, stat) in servers.iter().flat_map(Self::iter) {
            let total = commands.entry(name.to_owned()).or_insert(NEVER);
            total.calls += stat.calls;
            total.usec += stat.usec;
        }
        Self(commands)
    }

    /// What `command` did; a command the report does not name ran never.
    #[must_use]
    pub fn get(&self, command: &str) -> CommandStat {
        self.0.get(command).copied().unwrap_or(NEVER)
    }

    /// Every command the report names, with what it did, by name.
    pub fn iter(&self) -> impl Iterator<Item = (&str, CommandStat)> {
        self.0.iter().map(|(name, stat)| (name.as_str(), *stat))
    }

    /// The figures of the scripts these counters, which are a window's difference, tell of.
    #[must_use]
    pub fn script_figures(&self) -> ScriptFigures {
        let mut figures = ScriptFigures {
            scripts: 0,
            commands: 0,
            script_usec: 0,
        };
        for (name, stat) in self.iter() {
            match name {
                "evalsha" | "eval" => {
                    figures.scripts += stat.calls;
                    figures.script_usec += stat.usec;
                }
                "info" => {}
                _command => figures.commands += stat.calls,
            }
        }
        figures
    }

    /// What ran after `earlier` was read, command by command.
    pub fn since(&self, earlier: &Self) -> Result<Self, CommandStatsError> {
        if let Some(lost) = earlier.0.keys().find(|name| !self.0.contains_key(*name)) {
            return Err(CommandStatsError::WentBack(lost.clone()));
        }
        let mut between = BTreeMap::new();
        for (name, now) in &self.0 {
            let before = earlier.get(name);
            let calls = now.calls.checked_sub(before.calls);
            let usec = now.usec.checked_sub(before.usec);
            let (Some(calls), Some(usec)) = (calls, usec) else {
                return Err(CommandStatsError::WentBack(name.clone()));
            };
            between.insert(name.clone(), CommandStat { calls, usec });
        }
        Ok(Self(between))
    }
}

fn field(fields: &str, name: &str) -> Option<u64> {
    fields
        .split(',')
        .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))?
        .parse()
        .ok()
}

#[cfg(test)]
#[path = "command_stats_test.rs"]
mod command_stats_test;
