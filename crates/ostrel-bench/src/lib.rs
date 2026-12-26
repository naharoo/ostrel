//! The benchmark harness behind `just bench`: it measures, prints a table and asserts no number.

pub mod affinity;
pub mod args;
pub mod claim_chain;
pub mod command_stats;
pub mod connection_check;
pub mod connections;
pub mod cpu_plan;
pub mod decomposition;
pub mod engine;
pub mod method_costs;
pub mod postgres;
pub mod postgres_reading;
pub mod prefix_unlink;
pub mod profile;
pub mod quiet;
pub mod refusal;
pub mod remote;
pub mod remote_reset;
pub mod reset;
pub mod samples;
pub mod selection;
pub mod support_window;
pub mod table;
pub mod unlink_command;
pub mod valkey_reading;
pub mod wake_round;
