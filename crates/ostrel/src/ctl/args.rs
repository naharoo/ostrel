//! The arguments of `ostrel ctl`.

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
