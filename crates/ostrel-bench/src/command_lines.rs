//! The lines told beside a window of calls for the scripts the Backend ran during it.

use std::time::Duration;

use crate::command_stats::CommandStats;

/// One line per command of the window `between`, naming the number of calls in flight it covers.
pub fn command_lines(in_flight: usize, between: &CommandStats, took: Duration) -> Vec<String> {
    ["evalsha", "eval", "publish"]
        .into_iter()
        .map(|command| {
            let stat = between.get(command);
            #[expect(
                clippy::cast_precision_loss,
                reason = "counts far below 2^52 are exact as floats"
            )]
            let (per_second, busy) = (
                stat.calls as f64 / took.as_secs_f64(),
                stat.usec as f64 / 1e6 / took.as_secs_f64() * 100.0,
            );
            format!(
                "redis during {in_flight} in flight: {command} {} calls, {per_second:.0}/s, {} us in all ({busy:.1}% of the run)",
                stat.calls, stat.usec
            )
        })
        .collect()
}

#[cfg(test)]
#[path = "command_lines_test.rs"]
mod command_lines_test;
