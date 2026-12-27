//! What a move says about the trace of its call: whether it is sampled, which the sampled flag of the trace
//! flags its admission carried says, so that a node reads the record of a call that ended for its spans only when
//! its trace is sampled. Every scenario compares the first answer with the answer to the same request sent again.

use std::time::Duration;
use crate::conformance::samples::SampleDeadline as _;

use ostrel_gateway_proto::identifiers::AttemptRef;
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, TraceContext};

use super::broadcast::broadcast_to;
use super::move_identity::{
    accepted, applied, branch_attempt, invoices, moved_by_cancel, responder_in,
};
use super::retrying::{by_id, cancel_request, lost};
use super::samples::{
    ATTEMPT_LEASE_TTL, claim_request, dispatch_to, group, later, new_call, unicast_attempt,
};
use super::scenarios::ok_result;
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::Backend;
use crate::types::{CollectRule, Moved, NewCall, Next};

const ADMITTED_AFTER: Duration = Duration::from_secs(7);
pub(super) const TRACE: &str = "0af7651916cd43dd8448eb211c80319c";
const CALLER_SPAN: &str = "b7ad6b7169203331";

pub(super) fn traceparent(flags: &str) -> String {
    format!("00-{TRACE}-{CALLER_SPAN}-{flags}")
}

/// Admits a call whose trace context carries `traceparent` and, for a unicast call, has a responder claim its
/// first attempt; for a Broadcast call, to the groups `eu` and `us`, has each claim its branch's attempt.
pub(super) async fn admitted_with<B: Backend>(
    fixture: &ConformanceFixture<B>,
    traceparent: &str,
    broadcast: bool,
) -> Result<NewCall, ConformanceError> {
    let backend = fixture.backend();
    let admitted_at = later(conformance_start(), ADMITTED_AFTER);
    fixture.clock().set(admitted_at)?;
    let mut call = new_call(&invoices(), admitted_at);
    call.record.trace = Some(TraceContext {
        traceparent: traceparent.to_owned(),
        tracestate: String::new(),
        baggage: String::new(),
    });
    if broadcast {
        call.record.exchange_pattern = ExchangePattern::StreamRequest.into();
        if let Some(policy) = call.record.policy.as_mut() {
            policy.dispatch = Dispatch::Broadcast.into();
        }
    }
    backend.admit(call.clone()).await?;
    if broadcast {
        let eu = responder_in(backend, "eu", "eu").await?;
        let us = responder_in(backend, "us", "us").await?;
        backend
            .dispatch(
                &call.call_id,
                broadcast_to(&["eu", "us"], Some(CollectRule::All), call.deadline()),
            )
            .await?;
        backend
            .claim_invocations(claim_request(&eu, "claim-eu", 1))
            .await?;
        backend
            .claim_invocations(claim_request(&us, "claim-us", 1))
            .await?;
    } else {
        let responder = responder_in(backend, "billing", "billing-eu").await?;
        backend
            .dispatch(
                &call.call_id,
                dispatch_to(&group("billing-eu"), call.deadline()),
            )
            .await?;
        backend
            .claim_invocations(claim_request(&responder, "claim-billing", 1))
            .await?;
    }
    Ok(call)
}

/// Whether the move of the final result of a unicast call admitted with `traceparent` says its trace is sampled,
/// and whether the same result sent again says the same.
async fn sampled_by_result_of<F: BackendFactory>(
    factory: &F,
    traceparent: &str,
) -> Result<(bool, bool), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let call = admitted_with(&fixture, traceparent, false).await?;
    let attempt = unicast_attempt(call.call_id, 1);
    let backend = fixture.backend();
    let first = accepted(
        backend
            .complete(&attempt, ok_result("done"), Next::Final)
            .await?,
    )?;
    let again = accepted(
        backend
            .complete(&attempt, ok_result("done"), Next::Final)
            .await?,
    )?;
    Ok((first.call.sampled, again.call.sampled))
}

pub async fn f382_a_move_says_whether_the_trace_of_its_call_is_sampled<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for (flags, sampled) in [("01", true), ("00", false), ("03", true), ("02", false)] {
        assert_eq!(
            sampled_by_result_of(factory, &traceparent(flags)).await?,
            (sampled, sampled),
            "a result of a call whose trace flags are {flags}"
        );
    }
    assert_eq!(
        sampled_by_result_of(factory, "not a traceparent").await?,
        (false, false),
        "a result of a call whose trace context cannot be read"
    );
    a_cancel_and_a_loss_say_it_too(factory).await?;
    a_broadcast_branch_says_it_too(factory).await
}

fn assert_sampled(what: &str, moved: &Moved, sampled: bool) {
    assert_eq!(moved.call.sampled, sampled, "{what}");
}

async fn a_cancel_and_a_loss_say_it_too<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for (flags, sampled) in [("01", true), ("00", false)] {
        let fixture = ConformanceFixture::new(factory).await?;
        let call = admitted_with(&fixture, &traceparent(flags), false).await?;
        let backend = fixture.backend();
        let stopping = moved_by_cancel(
            backend
                .cancel(by_id(call.call_id), cancel_request())
                .await?,
        )?;
        assert_sampled(&format!("a cancel, flags {flags}"), &stopping, sampled);
        let cancelled_again = moved_by_cancel(
            backend
                .cancel(by_id(call.call_id), cancel_request())
                .await?,
        )?;
        assert_sampled(
            &format!("a cancel sent again, flags {flags}"),
            &cancelled_again,
            sampled,
        );

        let fixture = ConformanceFixture::new(factory).await?;
        let call = admitted_with(&fixture, &traceparent(flags), false).await?;
        let attempt: AttemptRef = unicast_attempt(call.call_id, 1);
        let backend = fixture.backend();
        fixture
            .clock()
            .set(later(backend.now().await?, ATTEMPT_LEASE_TTL))?;
        let ended = applied(backend.resolve(lost(&attempt, Next::Final)).await?)?;
        assert_sampled(&format!("a lost attempt, flags {flags}"), &ended, sampled);
    }
    Ok(())
}

async fn a_broadcast_branch_says_it_too<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for (flags, sampled) in [("01", true), ("00", false)] {
        let fixture = ConformanceFixture::new(factory).await?;
        let call = admitted_with(&fixture, &traceparent(flags), true).await?;
        let attempt = branch_attempt(call.call_id, "eu");
        let backend = fixture.backend();
        let first = accepted(
            backend
                .complete(&attempt, ok_result("eu"), Next::Final)
                .await?,
        )?;
        assert_sampled(&format!("a branch result, flags {flags}"), &first, sampled);
        let again = accepted(
            backend
                .complete(&attempt, ok_result("eu"), Next::Final)
                .await?,
        )?;
        assert_sampled(
            &format!("a branch result sent again, flags {flags}"),
            &again,
            sampled,
        );
    }
    Ok(())
}
