use std::fmt::Display;

use super::{SemanticRule, Severity};
use crate::contract_descriptor::ElementPath;

/// One broken semantic rule: its code, where it is broken and why.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{path}: {rule}: {message}")]
pub struct SemanticViolation {
    pub rule: SemanticRule,
    pub path: ElementPath,
    pub message: String,
}

impl SemanticViolation {
    pub fn severity(&self) -> Severity {
        self.rule.severity()
    }
}

/// How a message shows a value a rule requires but did not get: `not <value>`, or `but it is unset`.
pub(super) fn instead<T: Display>(value: Option<T>) -> String {
    value.map_or_else(
        || "but it is unset".to_owned(),
        |value| format!("not {value}"),
    )
}

#[cfg(test)]
#[path = "violation_test.rs"]
mod violation_test;
