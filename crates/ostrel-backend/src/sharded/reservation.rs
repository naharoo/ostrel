use std::time::Duration;

/// How long a reservation of a quota holds it while the admission it was taken for has not confirmed it: as long
/// as the lease of an attempt, so that what a node that died between the two steps leaves behind is gone by the
/// time its calls would have been retried.
pub const RESERVATION_LEASE: Duration = Duration::from_secs(30);
