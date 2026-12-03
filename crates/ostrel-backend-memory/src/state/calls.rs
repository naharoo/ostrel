/// Call records with their branches and attempts, queued invocations, dedup records and quota counters.
#[derive(Debug, Default)]
pub(crate) struct CallsState {}

#[cfg(test)]
#[path = "calls_test.rs"]
mod calls_test;
