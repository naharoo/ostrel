use std::fmt;

/// Backend time: microseconds since the Unix epoch, never before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Ts(i64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TsError {
    #[error("backend time {unix_micros} µs is before the Unix epoch")]
    BeforeUnixEpoch { unix_micros: i64 },
}

impl Ts {
    pub const UNIX_EPOCH: Self = Self(0);

    pub fn unix_micros(self) -> i64 {
        self.0
    }
}

impl TryFrom<i64> for Ts {
    type Error = TsError;

    fn try_from(unix_micros: i64) -> Result<Self, Self::Error> {
        if unix_micros < 0 {
            return Err(TsError::BeforeUnixEpoch { unix_micros });
        }
        Ok(Self(unix_micros))
    }
}

const MICROS_PER_SECOND: i64 = 1_000_000;
const NANOS_PER_MICRO: i32 = 1_000;

impl From<Ts> for prost_types::Timestamp {
    fn from(ts: Ts) -> Self {
        Self {
            seconds: ts.0 / MICROS_PER_SECOND,
            nanos: i32::try_from(ts.0 % MICROS_PER_SECOND)
                .map_or(0, |micros| micros * NANOS_PER_MICRO),
        }
    }
}

impl fmt::Display for Ts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[cfg(test)]
#[path = "ts_test.rs"]
mod ts_test;
