use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::Ts;
use sha2::{Digest as _, Sha256};

use super::calls::QuotaCheck;

/// The longest span a rate quota's burst may cover, in microseconds: a year and a day, which keeps every arrival
/// time within the integers a script holds exactly.
const MAX_SPAN_MICROS: f64 = 31_622_400_000_000.0;

const MICROS_PER_SECOND: f64 = 1_000_000.0;

/// The key of a quota's state: `sha256(quota_name || 0x00 || key)`.
pub fn quota_key_hash(name: &str, key: &str) -> [u8; 32] {
    Sha256::new()
        .chain_update(name.as_bytes())
        .chain_update([0])
        .chain_update(key.as_bytes())
        .finalize()
        .into()
}

/// Why a quota's terms cannot be enforced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum QuotaTermsError {
    #[error("a rate must be a number above zero")]
    RateNotPositive,
    #[error("a rate may not exceed one call per microsecond")]
    RateTooFine,
    #[error("a burst at this rate spans more than a year")]
    RateOutOfRange,
    #[error("a burst must be at least one")]
    ZeroBurst,
    #[error("a concurrency limit must be at least one")]
    ZeroSlots,
}

/// The terms of a GCRA rate quota in whole microseconds: the emission interval `T = 1/rate`, rounded up so that
/// a key is never admitted faster than its rate, and the tolerance `τ = T × (burst − 1)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateTerms {
    interval_micros: i64,
    tolerance_micros: i64,
}

/// What GCRA decides about one call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateDecision {
    /// The call may pass; the key's theoretical arrival time becomes `tat_micros`.
    Allowed { tat_micros: i64 },
    /// The call may not pass until `retry_after` has gone by; nothing is consumed.
    Denied { retry_after: Duration },
}

impl RateTerms {
    pub fn new(rate_per_second: f64, burst: u32) -> Result<Self, QuotaTermsError> {
        if !rate_per_second.is_finite() || rate_per_second <= 0.0 {
            return Err(QuotaTermsError::RateNotPositive);
        }
        if rate_per_second > MICROS_PER_SECOND {
            return Err(QuotaTermsError::RateTooFine);
        }
        if burst == 0 {
            return Err(QuotaTermsError::ZeroBurst);
        }
        let interval = (MICROS_PER_SECOND / rate_per_second).ceil();
        if interval * f64::from(burst) > MAX_SPAN_MICROS {
            return Err(QuotaTermsError::RateOutOfRange);
        }
        let interval_micros = whole_micros(interval);
        Ok(Self {
            interval_micros,
            tolerance_micros: interval_micros * (i64::from(burst) - 1),
        })
    }

    pub fn interval_micros(&self) -> i64 {
        self.interval_micros
    }

    pub fn tolerance_micros(&self) -> i64 {
        self.tolerance_micros
    }

    /// Whether a call may pass at `now` when the key's theoretical arrival time is `tat_micros`, none for a key
    /// nobody has used or whose state is gone.
    pub fn decide(&self, tat_micros: Option<i64>, now: Ts) -> RateDecision {
        let now = now.unix_micros();
        let tat = tat_micros.map_or(now, |tat| tat.max(now));
        let allowed_from = tat - self.tolerance_micros;
        if now >= allowed_from {
            return RateDecision::Allowed {
                tat_micros: tat + self.interval_micros,
            };
        }
        RateDecision::Denied {
            retry_after: Duration::from_micros((allowed_from - now).unsigned_abs()),
        }
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "the caller has bounded a whole, positive number of microseconds by a year"
)]
fn whole_micros(micros: f64) -> i64 {
    micros as i64
}

/// A quota a call asks to be checked against, with terms a Backend can enforce.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuotaTerms {
    Rate {
        name: String,
        key_hash: [u8; 32],
        terms: RateTerms,
    },
    Concurrency {
        name: String,
        key_hash: [u8; 32],
        max_in_flight: NonZeroU32,
    },
}

impl QuotaTerms {
    pub fn of(check: &QuotaCheck) -> Result<Self, QuotaTermsError> {
        match check {
            QuotaCheck::Rate {
                name,
                key_hash,
                rate_per_second,
                burst,
            } => Ok(Self::Rate {
                name: name.clone(),
                key_hash: *key_hash,
                terms: RateTerms::new(*rate_per_second, *burst)?,
            }),
            QuotaCheck::Concurrency {
                name,
                key_hash,
                max_in_flight,
            } => Ok(Self::Concurrency {
                name: name.clone(),
                key_hash: *key_hash,
                max_in_flight: NonZeroU32::new(*max_in_flight).ok_or(QuotaTermsError::ZeroSlots)?,
            }),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Rate { name, .. } | Self::Concurrency { name, .. } => name,
        }
    }

    pub fn key_hash(&self) -> [u8; 32] {
        match self {
            Self::Rate { key_hash, .. } | Self::Concurrency { key_hash, .. } => *key_hash,
        }
    }
}

impl QuotaCheck {
    pub fn name(&self) -> &str {
        match self {
            Self::Rate { name, .. } | Self::Concurrency { name, .. } => name,
        }
    }
}

#[cfg(test)]
#[path = "quota_test.rs"]
mod quota_test;
