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
/// The bound is a working set. Every push of a package makes a pool of its own, so the rules of superseded
/// revisions are never looked up again and each keeps its pool alive; when the cache is full it drops the rules
/// that nothing used since it last made room (a rule gets a second chance for each use), and only if all were used
/// does it drop them all. A call holds the rule it evaluates by `Arc`, so nothing in use is ever freed under it.
#[derive(Debug)]
pub struct ProgramCache<T> {
    capacity: usize,
    kept: Mutex<Kept<T>>,
}

#[derive(Debug)]
struct Kept<T> {
    len: usize,
    by_text: HashMap<String, Vec<Entry<T>>>,
}

#[derive(Debug)]
struct Entry<T> {
    request: MessageDescriptor,
    rule: Arc<T>,
    used_since_room_was_made: bool,
}

impl<T> Kept<T> {
    fn get(&mut self, source: &str, request: &MessageDescriptor) -> Option<Arc<T>> {
        let entry = self
            .by_text
            .get_mut(source)?
            .iter_mut()
            .find(|entry| entry.request == *request)?;
        entry.used_since_room_was_made = true;
        Some(Arc::clone(&entry.rule))
    }

    /// Drops the rules nothing used since room was last made, and all of them if that frees none.
    fn make_room(&mut self, capacity: usize) {
        for entries in self.by_text.values_mut() {
            entries.retain_mut(|entry| std::mem::take(&mut entry.used_since_room_was_made));
        }
        self.by_text.retain(|_, entries| !entries.is_empty());
        self.len = self.by_text.values().map(Vec::len).sum();
        if self.len >= capacity {
            self.by_text.clear();
            self.len = 0;
        }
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
        if kept.len >= self.capacity {
            kept.make_room(self.capacity);
        }
        if kept.len < self.capacity {
            kept.len += 1;
            kept.by_text
                .entry(source.as_str().to_owned())
                .or_default()
                .push(Entry {
                    request: request.clone(),
                    rule: Arc::clone(&compiled),
                    used_since_room_was_made: false,
                });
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
