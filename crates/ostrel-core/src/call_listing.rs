//! The types of a calls listing, as the control plane asks for one and reads the answer.

pub use ostrel_backend::ShardIndex;
pub use ostrel_backend::types::{
    AttemptRecord, BranchRecord, CallFilter, CallRecord, CallState, CallSummary, CallsShown,
    CancelMark, CollectRule, Cursor, DecidedOutcome, DedupRecord, DedupRecordState,
    DispatchedAttempt, ForwardedToken, Page, Paged, SessionId, SpanId, StateFilter, StoppingMark,
};
