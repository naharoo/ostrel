//! The programs compiled from the contract expressions that read an op's request, kept for the revisions a node
//! has admitted calls of.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use ostrel_config::CelExpression;
use prost_reflect::MessageDescriptor;

use super::CallRule;
use crate::cel::{CompileError, CompiledExpression};

/// How many distinct rules the cache keeps, the bound the CEL compiler keeps its own programs by.
pub const CALL_RULE_CACHE_CAPACITY: usize = 4_096;

/// The programs compiled from expressions that read an op's request, by their text and request type.
///
/// What a compiled rule depends on is its text and the request type it was compiled against, which is a type of
/// one revision's descriptor pool, so a revision that changes the request type compiles anew. A descriptor is
/// compared, not hashed, so the rules of one text are searched by their descriptor.
///
/// The first [`CALL_RULE_CACHE_CAPACITY`] distinct rules are kept and none is ever evicted: a rule beyond the
/// bound is compiled for the call that needs it and dropped, and every call holds the rule it evaluates by `Arc`.
#[derive(Debug)]
pub struct ProgramCache<T> {
    capacity: usize,
    kept: Mutex<Kept<T>>,
}

#[derive(Debug)]
struct Kept<T> {
    len: usize,
    by_text: HashMap<String, Vec<(MessageDescriptor, Arc<T>)>>,
}

impl<T> Kept<T> {
    fn get(&self, source: &str, request: &MessageDescriptor) -> Option<Arc<T>> {
        self.by_text
            .get(source)?
            .iter()
            .find(|(kept_request, _rule)| kept_request == request)
            .map(|(_request, rule)| Arc::clone(rule))
    }
}

impl<T> Default for ProgramCache<T> {
    fn default() -> Self {
        Self::with_capacity(CALL_RULE_CACHE_CAPACITY)
    }
}

impl<T> ProgramCache<T> {
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            capacity,
            kept: Mutex::new(Kept {
                len: 0,
                by_text: HashMap::new(),
            }),
        }
    }

    /// The rule `source` compiles to against `request`: the one kept for them, else the one `compile` makes, kept
    /// if there is room. A rule that does not compile is never kept, so every call it governs is refused alike.
    pub fn rule(
        &self,
        source: &CelExpression,
        request: &MessageDescriptor,
        compile: impl FnOnce() -> Result<T, CompileError>,
    ) -> Result<Arc<T>, CompileError> {
        if let Some(kept) = self.kept().get(source.as_str(), request) {
            return Ok(kept);
        }
        let compiled = Arc::new(compile()?);
        let mut kept = self.kept();
        if let Some(raced) = kept.get(source.as_str(), request) {
            return Ok(raced);
        }
        if kept.len < self.capacity {
            kept.len += 1;
            kept.by_text
                .entry(source.as_str().to_owned())
                .or_default()
                .push((request.clone(), Arc::clone(&compiled)));
        }
        Ok(compiled)
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, Kept<T>> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The compiled `authz.call` rules of a contract's ops.
pub type CallRuleCache = ProgramCache<CallRule>;

/// The compiled group target expressions of a contract's ops.
pub type GroupTargetCache = ProgramCache<CompiledExpression<String>>;

#[cfg(test)]
#[path = "call_rule_cache_test.rs"]
mod call_rule_cache_test;
