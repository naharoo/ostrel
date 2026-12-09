use std::num::NonZeroU64;

/// The id of a progress report: a number the node draws for each report it hands a Backend.
///
/// It tells a report sent again from a new report of equal content; a Backend keeps what it was given and
/// compares it for equality with the id of the report it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ReportId(NonZeroU64);

impl ReportId {
    pub fn from_nonzero(number: NonZeroU64) -> Self {
        Self(number)
    }

    pub fn get(self) -> u64 {
        self.0.get()
    }
}

#[cfg(test)]
#[path = "report_id_test.rs"]
mod report_id_test;
