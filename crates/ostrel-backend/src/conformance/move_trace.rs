//! What a move says about the trace id of its call: the 32 hex digits of the id its admission carried when its
//! trace is sampled, and none when it is not, so that a node observing the end of a call that another node admitted
//! can link the observation to the trace without reading the call back. Every scenario compares the first answer
//! with the answer to the same request sent again.

use ostrel_gateway_proto::identifiers::AttemptRef;

use super::move_identity::{accepted, applied, branch_attempt, moved_by_cancel};
use super::move_sampled::{TRACE, admitted_with, traceparent};
use super::retrying::{by_id, cancel_request, lost};
use super::samples::{ATTEMPT_LEASE_TTL, later, unicast_attempt};
use super::scenarios::ok_result;
use super::{BackendFactory, ConformanceError, ConformanceFixture};
use crate::Backend;
use crate::types::{Moved, Next};

fn named(sampled: bool) -> Option<String> {
    sampled.then(|| TRACE.to_owned())
}

fn assert_trace_id(what: &str, moved: &Moved, expected: Option<&str>) {
    assert_eq!(moved.call.trace_id.as_deref(), expected, "{what}");
}

pub async fn f404_a_move_names_the_trace_id_of_a_sampled_call_and_none_of_another<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for (flags, sampled) in [("01", true), ("00", false), ("03", true), ("02", false)] {
        let expected = named(sampled);
        let expected = expected.as_deref();
        let flags_of = format!("flags {flags}");

        let fixture = ConformanceFixture::new(factory).await?;
        let call = admitted_with(&fixture, &traceparent(flags), false).await?;
        let attempt = unicast_attempt(call.call_id, 1);
        let backend = fixture.backend();
        let first = accepted(
            backend
                .complete(&attempt, ok_result("done"), Next::Final)
                .await?,
        )?;
        assert_trace_id(&format!("a result, {flags_of}"), &first, expected);
        let again = accepted(
            backend
                .complete(&attempt, ok_result("done"), Next::Final)
                .await?,
        )?;
        assert_trace_id(
            &format!("a result sent again, {flags_of}"),
            &again,
            expected,
        );

        let fixture = ConformanceFixture::new(factory).await?;
        let call = admitted_with(&fixture, &traceparent(flags), false).await?;
        let backend = fixture.backend();
        let stopping = moved_by_cancel(
            backend
                .cancel(by_id(call.call_id), cancel_request())
                .await?,
        )?;
        assert_trace_id(&format!("a cancel, {flags_of}"), &stopping, expected);
        let again = moved_by_cancel(
            backend
                .cancel(by_id(call.call_id), cancel_request())
                .await?,
        )?;
        assert_trace_id(
            &format!("a cancel sent again, {flags_of}"),
            &again,
            expected,
        );

        let fixture = ConformanceFixture::new(factory).await?;
        let call = admitted_with(&fixture, &traceparent(flags), false).await?;
        let attempt: AttemptRef = unicast_attempt(call.call_id, 1);
        let backend = fixture.backend();
        fixture
            .clock()
            .set(later(backend.now().await?, ATTEMPT_LEASE_TTL))?;
        let ended = applied(backend.resolve(lost(&attempt, Next::Final)).await?)?;
        assert_trace_id(&format!("a lost attempt, {flags_of}"), &ended, expected);

        let fixture = ConformanceFixture::new(factory).await?;
        let call = admitted_with(&fixture, &traceparent(flags), true).await?;
        let attempt = branch_attempt(call.call_id, "eu");
        let backend = fixture.backend();
        let first = accepted(
            backend
                .complete(&attempt, ok_result("eu"), Next::Final)
                .await?,
        )?;
        assert_trace_id(&format!("a branch result, {flags_of}"), &first, expected);
        let again = accepted(
            backend
                .complete(&attempt, ok_result("eu"), Next::Final)
                .await?,
        )?;
        assert_trace_id(
            &format!("a branch result sent again, {flags_of}"),
            &again,
            expected,
        );
    }

    let fixture = ConformanceFixture::new(factory).await?;
    let call = admitted_with(&fixture, "not a traceparent", false).await?;
    let attempt = unicast_attempt(call.call_id, 1);
    let unreadable = accepted(
        fixture
            .backend()
            .complete(&attempt, ok_result("done"), Next::Final)
            .await?,
    )?;
    assert_trace_id("a trace context that cannot be read", &unreadable, None);
    Ok(())
}
