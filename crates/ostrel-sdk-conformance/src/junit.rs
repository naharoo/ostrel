//! The report of a run in the JUnit XML format a CI system reads.

/// How one scenario ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Case {
    pub name: String,
    pub failure: Option<String>,
}

/// The report of `cases` as one suite called `suite`.
pub fn render(suite: &str, cases: &[Case]) -> String {
    let _ = (suite, cases);
    String::new()
}

#[cfg(test)]
#[path = "junit_test.rs"]
mod junit_test;
