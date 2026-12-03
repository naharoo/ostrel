pub(crate) use ostrel_backend::types::CallRecordError as CallSnapshotError;
pub(crate) use ostrel_backend::types::ValidatedCall as CallSnapshot;

#[cfg(test)]
#[path = "call_snapshot_test.rs"]
mod call_snapshot_test;
