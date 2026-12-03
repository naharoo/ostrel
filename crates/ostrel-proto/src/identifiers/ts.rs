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

impl fmt::Display for Ts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[cfg(test)]
#[path = "ts_test.rs"]
mod ts_test;
