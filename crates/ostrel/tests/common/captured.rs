//! The JSON lines a logger wrote to a buffer the test reads back.

use std::io;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::Value;

use super::ports::{port_bound, says};

#[derive(Clone, Default)]
pub(crate) struct Captured(Arc<Mutex<Vec<u8>>>);

impl io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl tracing_subscriber::fmt::MakeWriter<'_> for Captured {
    type Writer = Self;

    fn make_writer(&self) -> Self {
        self.clone()
    }
}

impl Captured {
    pub(crate) fn lines(&self) -> Vec<Value> {
        let bytes = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        String::from_utf8_lossy(&bytes)
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    /// The port of `port` once the node logged that it bound it.
    pub(crate) fn port(&self, port: &str) -> Option<u16> {
        self.lines().iter().find_map(|line| port_bound(line, port))
    }

    /// Waits until the node logged a line saying `msg`.
    pub(crate) async fn until_logged(&self, msg: &str) -> Result<(), String> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            if self.lines().iter().any(|line| says(line, msg)) {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(format!("the node never logged `{msg}`"));
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}
