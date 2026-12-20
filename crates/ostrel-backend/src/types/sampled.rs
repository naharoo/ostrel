use ostrel_gateway_proto::ostrel::gateway::v1::TraceContext;

/// Whether the trace context a call was admitted with has the sampled bit of its trace flags set. A call
/// admitted with no trace context, or one whose `traceparent` is not four dash-separated fields of a version, a
/// 32-digit trace id, a 16-digit parent id and two hex digits of flags, is not sampled.
///
/// Every Backend states this the same way, so that a node reading a move knows whether the spans of the call are
/// exported without reading the call back.
pub fn is_sampled(trace: Option<&TraceContext>) -> bool {
    sampled_trace_id(trace).is_some()
}

/// The 32-digit trace id of the trace context a call was admitted with when [`is_sampled`] holds, and none
/// otherwise. A move carries it so that a node observing the end of a call links the observation to its trace.
pub fn sampled_trace_id(trace: Option<&TraceContext>) -> Option<String> {
    let mut fields = trace?.traceparent.split('-');
    let (Some(_version), Some(trace_id), Some(parent_id), Some(flags)) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return None;
    };
    if trace_id.len() != 32 || parent_id.len() != 16 || flags.len() != 2 {
        return None;
    }
    u8::from_str_radix(flags, 16)
        .is_ok_and(|flags| flags & 1 == 1)
        .then(|| trace_id.to_owned())
}

#[cfg(test)]
#[path = "sampled_test.rs"]
mod sampled_test;
