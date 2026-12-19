//! The language of the patterns a scenario matches the frames, headers and results of a run against, and of
//! the templates it builds the frames and commands it sends from.

use std::collections::BTreeMap;

use serde_json::Value;

/// What a scenario captured so far: each name is bound once, to the value it first matched.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Captures {
    bound: BTreeMap<String, Value>,
}

impl Captures {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, name: &str) -> Option<&Value> {
        self.bound.get(name)
    }
}

/// A pattern that cannot be read: it is refused when the scenario is loaded, never while it runs.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PatternError {
    #[error("at `{path}`: `{name}` is no operator")]
    UnknownOperator { path: String, name: String },
    #[error("at `{path}`: an operator stands alone in its object")]
    OperatorBesideKeys { path: String },
    #[error("at `{path}`: the regular expression does not compile: {reason}")]
    BadRegex { path: String, reason: String },
    #[error("at `{path}`: `{name}` takes {wants}")]
    BadOperand {
        path: String,
        name: String,
        wants: &'static str,
    },
}

/// Why a value does not match a pattern, and where.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("not implemented")]
pub struct Mismatch;

/// A template that cannot be filled.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SubstitutionError {
    #[error("the capture ${name} is not bound")]
    Unbound { name: String },
}

/// A checked pattern.
#[derive(Debug, Clone, PartialEq)]
pub struct Pattern(Value);

impl Pattern {
    pub fn parse(value: &Value) -> Result<Self, PatternError> {
        Ok(Self(value.clone()))
    }

    /// Matches `actual`, binding the names the pattern captures when, and only when, all of it matches.
    pub fn matches(&self, actual: &Value, captures: &mut Captures) -> Result<(), Mismatch> {
        let _ = (&self.0, actual, captures);
        Err(Mismatch)
    }
}

/// `template` with each `"$name"` replaced by what `captures` bound.
pub fn substitute(template: &Value, captures: &Captures) -> Result<Value, SubstitutionError> {
    let _ = (template, captures);
    Err(SubstitutionError::Unbound {
        name: String::new(),
    })
}

#[cfg(test)]
#[path = "pattern_test.rs"]
mod pattern_test;
