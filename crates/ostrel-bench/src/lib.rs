//! The benchmark harness behind `just bench`: it measures, prints a table and asserts no number.

pub mod affinity;
pub mod args;
pub mod claim_chain;
pub mod command_stats;
pub mod connections;
pub mod cpu_plan;
pub mod decomposition;
pub mod method_costs;
pub mod profile;
pub mod refusal;
pub mod samples;
pub mod selection;
pub mod table;
pub mod wake_round;
