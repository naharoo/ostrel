use std::time::Duration;

/// The `auth.cel` limits every expression is compiled and evaluated under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CelLimits {
    max_expression_length: usize,
    max_cost: u64,
    eval_timeout: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CelLimitsError {
    #[error("auth.cel.max_expression_length must be at least 1")]
    ZeroMaxExpressionLength,
    #[error("auth.cel.max_cost must be at least 1")]
    ZeroMaxCost,
    #[error("auth.cel.eval_timeout must be greater than zero")]
    ZeroEvalTimeout,
}

impl CelLimits {
    /// `max_expression_length` is in bytes of source; `max_cost` in cost units, one per evaluated expression node.
    pub fn new(
        max_expression_length: usize,
        max_cost: u64,
        eval_timeout: Duration,
    ) -> Result<Self, CelLimitsError> {
        if max_expression_length == 0 {
            return Err(CelLimitsError::ZeroMaxExpressionLength);
        }
        if max_cost == 0 {
            return Err(CelLimitsError::ZeroMaxCost);
        }
        if eval_timeout.is_zero() {
            return Err(CelLimitsError::ZeroEvalTimeout);
        }
        Ok(Self {
            max_expression_length,
            max_cost,
            eval_timeout,
        })
    }

    /// Limits whose evaluation time is spent before an evaluation starts, which [`Self::new`] refuses: the
    /// deadline of such an evaluation is its own start, which the monotonic clock never reads as earlier, so the
    /// time bound trips at its first poll with no clock to tick.
    #[cfg(test)]
    pub(crate) fn already_spent(max_expression_length: usize, max_cost: u64) -> Self {
        Self {
            max_expression_length,
            max_cost,
            eval_timeout: Duration::ZERO,
        }
    }

    pub fn max_expression_length(&self) -> usize {
        self.max_expression_length
    }

    pub fn max_cost(&self) -> u64 {
        self.max_cost
    }

    pub fn eval_timeout(&self) -> Duration {
        self.eval_timeout
    }
}

impl TryFrom<&ostrel_config::CelLimitsConfig> for CelLimits {
    type Error = CelLimitsError;

    fn try_from(config: &ostrel_config::CelLimitsConfig) -> Result<Self, Self::Error> {
        // A configured length that does not fit in `usize` exceeds every possible source length, as `usize::MAX`
        // does.
        let max_expression_length =
            usize::try_from(config.max_expression_length).unwrap_or(usize::MAX);
        Self::new(
            max_expression_length,
            config.max_cost,
            config.eval_timeout.into(),
        )
    }
}

#[cfg(test)]
#[path = "limits_test.rs"]
mod limits_test;
