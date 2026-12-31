use std::sync::Arc;

use ostrel_core::local_seats::LocalSeats;
use ostrel_core::metrics::Metrics;

/// The seats of the Sessions of a node, whose refused reservations its metrics endpoint shows.
pub(super) fn counted_in(metrics: &Metrics) -> Arc<LocalSeats> {
    let seats = LocalSeats::new();
    metrics.counting_seat_refusals_of(Arc::clone(&seats));
    seats
}
