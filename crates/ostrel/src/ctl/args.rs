//! The arguments of `ostrel ctl`.

use clap::builder::{NonEmptyStringValueParser, RangedI64ValueParser};
use clap::{Args, Subcommand, ValueEnum};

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
