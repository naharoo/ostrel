use super::{ResolvedOp, SemanticRule, SemanticViolation};
use crate::op_policy::{EffectiveStream, SourceLayer};

/// The `OpOptions` field holding the stream options.
const STREAM_OPTIONS: &str = "stream";

/// `STREAM_OPTIONS_STREAMING_ONLY`: a warning for stream options the rpc's own `(ostrel.op)` sets on a
/// request-response op. Inherited stream options are defaults for the streaming ops of their service or cluster.
pub(super) fn violations(op: &ResolvedOp<'_>) -> Vec<SemanticViolation> {
    let EffectiveStream {
        window_items,
        window_bytes,
        max_item_bytes,
        max_items,
        idle_timeout,
        validate_items,
    } = &op.policy().stream;
    let sources = [
        window_items.source,
        window_bytes.source,
        max_item_bytes.source,
        max_items.source,
        idle_timeout.source,
        validate_items.source,
    ];
    if op.is_streaming() || !sources.contains(&SourceLayer::Op) {
        return Vec::new();
    }
    vec![op.violation(
        SemanticRule::StreamOptionsStreamingOnly,
        STREAM_OPTIONS,
        SourceLayer::Op,
        "`stream` options are ignored on a `REQUEST_RESPONSE` op".to_owned(),
    )]
}

#[cfg(test)]
#[path = "streams_test.rs"]
mod streams_test;
