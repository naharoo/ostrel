//! The Ostrel binary: its command line, its subcommands, and the node they wire together.

pub mod backend;
pub mod cli;
pub mod config_check;
pub mod contract;
pub mod control_client;
pub mod credentials;
pub mod ctl;
pub mod dev;
pub mod entry;
pub mod io;
pub mod keygen;
pub mod node;
pub mod profiling;
pub mod run;
pub mod secret_hash;
pub mod secrets;
pub mod signals;
pub mod telemetry;
mod terminal;
pub mod token;
pub mod version;

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod deploy_examples_test;
