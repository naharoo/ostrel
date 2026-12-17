//! The control plane of Ostrel: the Admin API the control port serves.

pub mod admin_api;
pub mod mcp;
pub mod ui;

mod client_source;
mod percent;

pub use client_source::{ClientSource, Source};
