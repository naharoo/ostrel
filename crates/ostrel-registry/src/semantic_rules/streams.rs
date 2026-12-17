use super::{ResolvedOp, SemanticRule, SemanticViolation};
use crate::op_policy::{EffectiveStream, PolicyField, SourceLayer};

/// The `OpOptions` field holding the stream options.
const STREAM_OPTIONS: &str = "stream";

/// `STREAM_OPTIONS_STREAMING_ONLY`, `STREAM_WINDOW_ITEMS` and `STREAM_WINDOW_BYTES`.
pub(super) fn violations(op: &ResolvedOp<'_>) -> Vec<SemanticViolation> {
    let mut found = ignored_options(op);
    found.extend(window_items(op));
    found.extend(window_bytes(op));
    found
}

/// `STREAM_OPTIONS_STREAMING_ONLY`: a warning for stream options the rpc's own `(ostrel.op)` sets on a
/// request-response op. Inherited stream options are defaults for the streaming ops of their service or cluster.
fn ignored_options(op: &ResolvedOp<'_>) -> Vec<SemanticViolation> {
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

/// `STREAM_WINDOW_ITEMS`: a stream whose window holds no item can never send its first one.
fn window_items(op: &ResolvedOp<'_>) -> Option<SemanticViolation> {
    let window_items = &op.policy().stream.window_items;
    (op.is_streaming() && window_items.value == 0).then(|| {
        op.violation(
            SemanticRule::StreamWindowItems,
            PolicyField::StreamWindowItems.path(),
            window_items.source,
            format!(
                "the `{}` exchange pattern needs `stream.window_items` of at least 1, not 0",
                op.exchange_pattern_name()
            ),
        )
    })
}

/// `STREAM_WINDOW_BYTES`: a window of bytes below the largest item can never be granted for that item, which no
/// grant could cover, so a stream that sends it stalls. A window of none sends no item.
fn window_bytes(op: &ResolvedOp<'_>) -> Option<SemanticViolation> {
    let stream = &op.policy().stream;
    let (window, largest) = (
        stream.window_bytes.value.bytes(),
        stream.max_item_bytes.value.bytes(),
    );
    (op.is_streaming() && (window == 0 || window < largest)).then(|| {
        op.violation(
            SemanticRule::StreamWindowBytes,
            PolicyField::StreamWindowBytes.path(),
            stream.window_bytes.source,
            format!(
                "the `{}` exchange pattern needs `stream.window_bytes` of at least `stream.max_item_bytes`, {largest} bytes, not {window}",
                op.exchange_pattern_name()
            ),
        )
    })
}

#[cfg(test)]
#[path = "streams_test.rs"]
mod streams_test;
