use serde::{Deserialize, Serialize};

/// The source text of a CEL expression from the config. It is compiled and type-checked against its
/// environment outside this crate; holding it in this type marks every place that needs that check.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(transparent)]
pub struct CelExpression(String);

impl CelExpression {
    pub fn new(source: impl Into<String>) -> Self {
        Self(source.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
#[path = "cel_expression_test.rs"]
mod cel_expression_test;
