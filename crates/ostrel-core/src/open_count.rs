//! A gauge of what is open on this node, which goes up when something opens and down on every way it ends.

use prometheus_client::metrics::gauge::Gauge;

/// How many connections or Sessions are open now. Whatever opens one holds an [`Open`] until it ends.
#[derive(Clone, Debug, Default)]
pub struct OpenCount {
    gauge: Gauge,
}

impl OpenCount {
    pub(crate) fn of(gauge: Gauge) -> Self {
        Self { gauge }
    }

    /// Counts one more open, until the returned guard is dropped.
    pub fn enter(&self) -> Open {
        let _before = self.gauge.inc();
        Open {
            gauge: self.gauge.clone(),
        }
    }

    /// How many guards of this count are alive.
    pub fn current(&self) -> i64 {
        self.gauge.get()
    }
}

/// One open connection or Session; dropping it, by whatever way the owner ends, counts it out.
#[derive(Debug)]
pub struct Open {
    gauge: Gauge,
}

impl Drop for Open {
    fn drop(&mut self) {
        let _before = self.gauge.dec();
    }
}

#[cfg(test)]
#[path = "open_count_test.rs"]
mod open_count_test;
