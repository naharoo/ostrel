//! The wire form of the instants and durations a listener sends.

use std::time::Duration;

use ostrel_gateway_proto::identifiers::Ts;
use prost_types::Timestamp;

use crate::node_clock::system_time;

/// The longest duration the wire holds. A timeout beyond it outlasts every call, which is what a caller
/// reading the saturated value learns too.
const LONGEST_DURATION: prost_types::Duration = prost_types::Duration {
    seconds: i64::MAX,
    nanos: 999_999_999,
};

/// The wire form of a Backend instant.
pub fn timestamp(instant: Ts) -> Timestamp {
    Timestamp::from(system_time(instant))
}

/// The wire form of a duration, saturated at the longest the wire holds.
pub fn wire_duration(duration: Duration) -> prost_types::Duration {
    prost_types::Duration::try_from(duration).unwrap_or(LONGEST_DURATION)
}
