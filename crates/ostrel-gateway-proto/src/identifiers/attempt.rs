use std::fmt;
use std::num::NonZeroU32;

use super::group::Branch;
use super::prefixed_id::CallId;

/// The number of an attempt within its call or branch: 1, 2, …
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AttemptNumber(NonZeroU32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AttemptNumberError {
    #[error("attempt numbers start at 1")]
    Zero,
}

impl AttemptNumber {
    pub const FIRST: Self = Self(NonZeroU32::MIN);

    pub fn get(self) -> u32 {
        self.0.get()
    }
}

impl TryFrom<u32> for AttemptNumber {
    type Error = AttemptNumberError;

    fn try_from(number: u32) -> Result<Self, Self::Error> {
        NonZeroU32::new(number)
            .map(Self)
            .ok_or(AttemptNumberError::Zero)
    }
}

impl fmt::Display for AttemptNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Identifies an attempt: `(call_id, branch, attempt)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AttemptRef {
    pub call_id: CallId,
    pub branch: Branch,
    pub attempt: AttemptNumber,
}

#[cfg(test)]
#[path = "attempt_test.rs"]
mod attempt_test;
