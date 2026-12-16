//! The arguments of `ostrel ctl`.

use clap::builder::{NonEmptyStringValueParser, RangedI64ValueParser};
use clap::{Args, Subcommand, ValueEnum};
use ostrel_config::{ConfigDuration, parse_duration};

/// What `ostrel ctl` takes: how to print, and which operation.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct CtlArgs {
    /// How the answer is printed.
    #[arg(long, global = true, value_enum, default_value_t = Output::Table)]
    pub output: Output,
    #[command(subcommand)]
    pub command: CtlCommand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Output {
    Table,
    Json,
    Yaml,
}

/// What every `list` takes.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct ListArgs {
    /// Ask one page of this many items and stop there, where the default follows every page.
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..=500))]
    pub limit: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum CtlCommand {
    /// Log in to the control plane with the device authorization grant.
    Login,
    /// Forget the login to the control plane.
    Logout,
    /// Who the token presented to the control plane is.
    Whoami,
    /// The nodes of the cluster.
    Nodes {
        #[command(subcommand)]
        command: NodesCommand,
    },
    /// The effective config of the cluster.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// The contracts the cluster holds, and their revisions.
    Contracts {
        #[command(subcommand)]
        command: ContractsCommand,
    },
    /// The ops the contracts declare, with their effective policy.
    Ops {
        #[command(subcommand)]
        command: OpsCommand,
    },
    /// The registrations of Responders.
    Registrations {
        #[command(subcommand)]
        command: RegistrationsCommand,
    },
    /// The calls of the cluster.
    Calls {
        #[command(subcommand)]
        command: CallsCommand,
    },
    /// The dedup records.
    Dedup {
        #[command(subcommand)]
        command: DedupCommand,
    },
    /// The audit events.
    Audit {
        #[command(subcommand)]
        command: AuditCommand,
    },
}

/// The longest reason the Admin API takes, in characters.
const LONGEST_REASON: usize = 256;

/// A reason for a cancel: given, and short enough for the Admin API.
fn reason(text: &str) -> Result<String, String> {
    let length = text.chars().count();
    if length == 0 {
        return Err("the reason is empty".to_owned());
    }
    if length > LONGEST_REASON {
        return Err(format!(
            "the reason is {length} characters; at most {LONGEST_REASON} are accepted"
        ));
    }
    Ok(text.to_owned())
}

/// A span of time in the duration grammar of the config.
fn span(text: &str) -> Result<ConfigDuration, String> {
    parse_duration(text).map_err(|refusal| refusal.to_string())
}

/// The states a call is listed or cancelled by, spelled as the Admin API spells them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CallState {
    #[value(name = "ADMITTED")]
    Admitted,
    #[value(name = "WAITING")]
    Waiting,
    #[value(name = "QUEUED")]
    Queued,
    #[value(name = "RUNNING")]
    Running,
    #[value(name = "BACKOFF")]
    Backoff,
    #[value(name = "COMPLETED")]
    Completed,
    #[value(name = "NON_TERMINAL")]
    NonTerminal,
}

impl CallState {
    pub(crate) fn wire_name(self) -> &'static str {
        match self {
            Self::Admitted => "ADMITTED",
            Self::Waiting => "WAITING",
            Self::Queued => "QUEUED",
            Self::Running => "RUNNING",
            Self::Backoff => "BACKOFF",
            Self::Completed => "COMPLETED",
            Self::NonTerminal => "NON_TERMINAL",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum RegistrationsCommand {
    /// List the live registrations.
    List {
        /// Only the registrations of this op.
        #[arg(long, value_parser = name())]
        op: Option<String>,
        /// Only the registrations of this group.
        #[arg(long, value_parser = name())]
        group: Option<String>,
        #[command(flatten)]
        list: ListArgs,
    },
    /// Remove a registration; an operator only. Its Session may register again.
    Deregister {
        #[arg(value_parser = name())]
        reg_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum CallsCommand {
    /// List call summaries.
    List {
        /// Only the calls of this op.
        #[arg(long, value_parser = name())]
        op: Option<String>,
        /// Only the calls in this state.
        #[arg(long, value_enum, ignore_case = true)]
        state: Option<CallState>,
        /// Only the calls of this tenant.
        #[arg(long, value_parser = name())]
        tenant: Option<String>,
        #[command(flatten)]
        list: ListArgs,
    },
    /// Show the record of a call.
    Get {
        #[arg(value_parser = name())]
        call_id: String,
    },
    /// Cancel a call; an operator only.
    Cancel {
        #[arg(value_parser = name())]
        call_id: String,
        /// Why, in at most 256 characters; it is recorded.
        #[arg(long, value_parser = reason)]
        reason: String,
    },
    /// Cancel the calls a filter names, at most 1,000 per request; an operator only.
    CancelBulk {
        #[arg(long, value_parser = name())]
        op: Option<String>,
        #[arg(long, value_parser = name())]
        client_id: Option<String>,
        #[arg(long, value_parser = name())]
        tenant: Option<String>,
        /// The calls in this state; the calls in progress where no state is named.
        #[arg(long, value_enum, ignore_case = true)]
        state: Option<CallState>,
        /// Why, in at most 256 characters; it is recorded.
        #[arg(long, value_parser = reason)]
        reason: String,
        /// Repeat the request until no call is left, where it asks once.
        #[arg(long)]
        all: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum DedupCommand {
    /// Show the dedup record of an op, a scope and an idempotency key; an operator only.
    Get {
        #[arg(long, value_parser = name())]
        op: String,
        #[arg(long, value_parser = name())]
        scope: String,
        #[arg(long, value_parser = name())]
        key: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum AuditCommand {
    /// List the audit events, newest first; an admin only.
    List {
        /// Only the events of this long ago or less, as `1h` or `1h30m`.
        #[arg(long, value_parser = span)]
        since: Option<ConfigDuration>,
        #[command(flatten)]
        list: ListArgs,
    },
}

/// A name that is given: the empty string names nothing.
fn name() -> NonEmptyStringValueParser {
    NonEmptyStringValueParser::new()
}

/// A revision number, which starts at one.
fn revision() -> RangedI64ValueParser<u32> {
    clap::value_parser!(u32).range(1..)
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum ContractsCommand {
    /// List the latest revision of each contract.
    List(ListArgs),
    /// Show the latest revision of a contract and its ops.
    Get {
        #[arg(value_parser = name())]
        package: String,
    },
    /// List the revisions of a contract, oldest first.
    Revisions {
        #[arg(value_parser = name())]
        package: String,
        #[command(flatten)]
        list: ListArgs,
    },
    /// Show what changed from one revision to another, and what would break.
    Diff {
        #[arg(value_parser = name())]
        package: String,
        /// The revision shown.
        #[arg(value_parser = revision())]
        revision: u32,
        /// The revision it is compared against.
        #[arg(value_parser = revision())]
        against: u32,
    },
    /// Delete a contract; an admin only, and refused while an op of it is in use.
    Delete {
        #[arg(value_parser = name())]
        package: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum OpsCommand {
    /// List the ops.
    List(ListArgs),
    /// Show an op with its effective policy and the layer that supplied each field.
    Get {
        #[arg(value_parser = name())]
        op: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum NodesCommand {
    /// List the nodes the Backend lists.
    List(ListArgs),
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum ConfigCommand {
    /// Print the effective config, with its hash.
    Get,
}

#[cfg(test)]
#[path = "args_test.rs"]
mod args_test;
