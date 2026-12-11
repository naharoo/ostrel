//! The probe of a node of a manual-clock cluster: what a scenario asks it, and how it answers.

use std::net::TcpListener;
use std::sync::Arc;

use crate::armed_loops::{Answer, Unreadable};

/// Why an ask or a nudge failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProbeError {
    #[error("the probe cannot be reached: {0}")]
    Io(String),
    #[error("the probe refused the line `{0}`")]
    Refused(String),
    #[error("the probe answered what is no answer: {0}")]
    Unreadable(#[from] Unreadable),
}

/// A probe that serves until it is dropped.
#[derive(Debug)]
pub struct Served {
    port: u16,
}

impl Served {
    pub fn port(&self) -> u16 {
        self.port
    }
}

/// Serves `listener`: the line `loops` is answered by what `source` returns when it is called after the line was
/// read, the line `advance` runs `advance` and is answered `done`, any other line is refused.
pub fn serve(
    listener: &TcpListener,
    _source: Arc<dyn Fn() -> Answer + Send + Sync>,
    _advance: Arc<dyn Fn() + Send + Sync>,
) -> std::io::Result<Served> {
    Ok(Served {
        port: listener.local_addr()?.port(),
    })
}

/// Asks the probe at `port` for the loops and the tallies of its node.
pub fn ask(_port: u16) -> Result<Answer, ProbeError> {
    Err(ProbeError::Io("not implemented".to_owned()))
}

/// Tells the probe at `port` that the offset file changed, without waiting for it to have followed.
pub fn nudge(_port: u16) -> Result<(), ProbeError> {
    Err(ProbeError::Io("not implemented".to_owned()))
}

#[cfg(test)]
#[path = "probe_test.rs"]
mod probe_test;
