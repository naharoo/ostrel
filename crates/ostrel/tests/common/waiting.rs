//! Waiting on the lines a node logged.

use std::time::Duration;

use super::captured::Captured;
use super::ports::says;

impl Captured {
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
