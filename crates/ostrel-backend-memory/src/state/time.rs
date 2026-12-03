use ostrel_proto::identifiers::Ts;

/// The latest Backend time handed out, which keeps Backend time non-decreasing even when the clock steps back.
#[derive(Debug, Default)]
pub(crate) struct TimeState {
    latest: Option<Ts>,
}

impl TimeState {
    /// Backend time for a clock reading: the reading, unless an earlier observation was later.
    pub(crate) fn observe(&mut self, clock_now: Ts) -> Ts {
        let now = self
            .latest
            .map_or(clock_now, |latest| latest.max(clock_now));
        self.latest = Some(now);
        now
    }
}

#[cfg(test)]
#[path = "time_test.rs"]
mod time_test;
