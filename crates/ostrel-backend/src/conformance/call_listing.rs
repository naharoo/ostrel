use std::num::NonZeroU32;
use crate::conformance::samples::SampleDeadline as _;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, OutcomeCode};
use ostrel_values::Ts;

use super::retrying::number;
use super::samples::{
    RESULT_RETENTION, cursor, dispatch_to, first_page, group, later, new_call, op,
};
use super::scenarios::{call_outcome, decided, queue, run};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::types::{
    CallFilter, CallSelector, CallState, CallSummary, CancelRequest, Cursor, NewCall, Next, Page,
    Resolve, ResolveReason, ResolveTarget, StateFilter,
};
use crate::{Backend, BackendError};

fn create() -> OpId {
    op("acme.orders.v1.Orders/Create")
}

fn refund() -> OpId {
    op("acme.billing.v1.Billing/Refund")
}

fn limit(items: u32) -> NonZeroU32 {
    NonZeroU32::new(items).unwrap_or(NonZeroU32::MIN)
}

fn of_op(op: OpId, state: Option<StateFilter>) -> CallFilter {
    CallFilter {
        op: Some(op),
        state,
        ..CallFilter::default()
    }
}

/// A new call of `op` admitted now, for `client_id` in `tenant`.
async fn admit_for<B: Backend>(
    backend: &FaultyBackend<B>,
    op: &OpId,
    client_id: &str,
    tenant: &str,
) -> Result<NewCall, ConformanceError> {
    let mut call = new_call(op, backend.now().await?);
    call.record.client_id = client_id.to_owned();
    call.record.scope = client_id.to_owned();
    call.record.tenant = tenant.to_owned();
    backend.admit(call.clone()).await?;
    Ok(call)
}

async fn cancel<B: Backend>(
    backend: &FaultyBackend<B>,
    call: &NewCall,
) -> Result<(), ConformanceError> {
    backend
        .cancel(
            CallSelector::CallId(call.call_id),
            CancelRequest {
                reason: "caller gave up".to_owned(),
                by: "client-a".to_owned(),
            },
        )
        .await?;
    Ok(())
}

/// The summary of `call`, admitted at `admitted_at`, in `state` with `outcome`.
fn summary_of(
    call: &NewCall,
    admitted_at: Ts,
    state: CallState,
    outcome: Option<ostrel_gateway_proto::ostrel::gateway::v1::Outcome>,
) -> CallSummary {
    CallSummary {
        call_id: call.call_id,
        op: call.op.clone(),
        state,
        tenant: call.record.tenant.clone(),
        scope: call.record.scope.clone(),
        client_id: call.record.client_id.clone(),
        admitted_at,
        deadline: call.deadline(),
        outcome,
    }
}

fn ids(summaries: &[CallSummary]) -> Vec<CallId> {
    summaries.iter().map(|summary| summary.call_id).collect()
}

fn by_call_id(mut call_ids: Vec<CallId>) -> Vec<CallId> {
    call_ids.sort();
    call_ids
}

/// Every call matching `filter`, reading page after page of `per_page`.
async fn all_pages<B: Backend>(
    backend: &FaultyBackend<B>,
    filter: &CallFilter,
    per_page: u32,
) -> Result<Vec<CallId>, ConformanceError> {
    let mut listed = Vec::new();
    let mut after: Option<Cursor> = None;
    loop {
        let page = backend
            .calls(
                filter.clone(),
                Page {
                    after,
                    limit: limit(per_page),
                },
            )
            .await?;
        listed.extend(ids(&page.items));
        match page.next {
            Some(next) => after = Some(next),
            None => return Ok(listed),
        }
    }
}

/// Asserts the summaries of client-a's calls of the create op in tenant-a: `admitted`, still `ADMITTED`, `queued`,
/// and `completed`, cancelled before any dispatch.
async fn assert_summaries<B: Backend>(
    backend: &FaultyBackend<B>,
    admitted: &NewCall,
    queued: &NewCall,
    completed: &NewCall,
) -> Result<(), ConformanceError> {
    let summaries = backend
        .calls(
            CallFilter {
                client_id: Some("client-a".to_owned()),
                tenant: Some("tenant-a".to_owned()),
                op: Some(create()),
                state: None,
                since: None,
            },
            first_page(limit(100)),
        )
        .await?
        .items;
    let mut expected = vec![
        summary_of(admitted, conformance_start(), CallState::Admitted, None),
        summary_of(queued, conformance_start(), CallState::Queued, None),
        summary_of(
            completed,
            conformance_start(),
            CallState::Completed,
            Some(call_outcome(
                completed.call_id,
                OutcomeCode::Cancelled,
                Executed::No,
                0,
            )),
        ),
    ];
    expected.sort_by_key(|summary| summary.call_id);
    assert_eq!(
        summaries, expected,
        "a summary carries the call's op, state, identities, times and final outcome"
    );

    Ok(())
}

pub async fn f129_calls_lists_the_calls_matching_every_field_of_its_filter_by_call_id<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let admitted = admit_for(backend, &create(), "client-a", "tenant-a").await?;
    let other_client = admit_for(backend, &create(), "client-b", "tenant-a").await?;
    let other_tenant = admit_for(backend, &create(), "client-a", "tenant-b").await?;
    let other_op = admit_for(backend, &refund(), "client-a", "tenant-a").await?;
    let queued = new_call(&create(), conformance_start());
    queue(backend, &queued).await?;
    let completed = admit_for(backend, &create(), "client-a", "tenant-a").await?;
    cancel(backend, &completed).await?;
    let all = by_call_id(vec![
        admitted.call_id,
        other_client.call_id,
        other_tenant.call_id,
        other_op.call_id,
        queued.call_id,
        completed.call_id,
    ]);
    let listing = |filter: CallFilter| backend.calls(filter, first_page(limit(100)));

    let everything = listing(CallFilter::default()).await?;
    assert_eq!(
        (ids(&everything.items), everything.next),
        (all, None),
        "without a filter every call is listed, by call id, on one page"
    );
    let cases = [
        ("an op", of_op(refund(), None), vec![other_op.call_id]),
        (
            "a client",
            CallFilter {
                client_id: Some("client-b".to_owned()),
                ..CallFilter::default()
            },
            vec![other_client.call_id],
        ),
        (
            "a tenant",
            CallFilter {
                tenant: Some("tenant-b".to_owned()),
                ..CallFilter::default()
            },
            vec![other_tenant.call_id],
        ),
        (
            "one state",
            of_op(create(), Some(StateFilter::Is(CallState::Queued))),
            vec![queued.call_id],
        ),
        (
            "every field at once",
            CallFilter {
                op: Some(create()),
                client_id: Some("client-a".to_owned()),
                tenant: Some("tenant-a".to_owned()),
                state: Some(StateFilter::Is(CallState::Admitted)),
                since: None,
            },
            vec![admitted.call_id],
        ),
        (
            "every non-terminal state",
            CallFilter {
                op: Some(create()),
                client_id: Some("client-a".to_owned()),
                tenant: Some("tenant-a".to_owned()),
                state: Some(StateFilter::NonTerminal),
                since: None,
            },
            by_call_id(vec![admitted.call_id, queued.call_id]),
        ),
        (
            "a state no call is in",
            of_op(create(), Some(StateFilter::Is(CallState::Running))),
            Vec::new(),
        ),
    ];
    for (what, filter, expected) in cases {
        assert_eq!(
            ids(&listing(filter).await?.items),
            expected,
            "filtering by {what} lists only the calls that match it"
        );
    }

    assert_summaries(backend, &admitted, &queued, &completed).await?;

    fixture
        .clock()
        .set(later(conformance_start(), RESULT_RETENTION))?;
    assert!(
        !ids(&listing(CallFilter::default()).await?.items).contains(&completed.call_id),
        "a call is not listed once it expired, without a sweep"
    );
    Ok(())
}

pub async fn f130_a_non_terminal_listing_of_one_finds_a_live_call_of_the_op_among_completed_ones<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut completed = Vec::new();
    for _ in 0..3 {
        let call = admit_for(backend, &create(), "client-a", "tenant-a").await?;
        cancel(backend, &call).await?;
        completed.push(call);
    }
    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    for _ in 0..3 {
        let call = admit_for(backend, &create(), "client-a", "tenant-a").await?;
        cancel(backend, &call).await?;
        completed.push(call);
    }
    let live_of_another_op = admit_for(backend, &refund(), "client-a", "tenant-a").await?;
    let in_progress = || {
        backend.calls(
            of_op(create(), Some(StateFilter::NonTerminal)),
            first_page(NonZeroU32::MIN),
        )
    };

    let found = in_progress().await?;
    assert_eq!(
        (ids(&found.items), found.next),
        (vec![running.call_id()], None),
        "a listing of one non-terminal call of the op finds the running call among the completed ones"
    );

    cancel(backend, &running.call).await?;
    backend
        .complete(
            &running.attempt(),
            crate::types::AttemptResult::Cancelled,
            Next::Final,
        )
        .await?;
    let found = in_progress().await?;
    assert_eq!(
        (ids(&found.items), found.next),
        (Vec::new(), None),
        "once every call of the op completed, none is in progress, whatever other ops have in flight"
    );
    assert_eq!(
        ids(&backend
            .calls(
                of_op(refund(), Some(StateFilter::NonTerminal)),
                first_page(NonZeroU32::MIN)
            )
            .await?
            .items),
        vec![live_of_another_op.call_id],
        "the other op's call is still in progress"
    );
    Ok(())
}

pub async fn f131_calls_pages_by_cursor_and_rejects_a_cursor_it_did_not_hand_out<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut admitted = Vec::new();
    for _ in 0..5 {
        admitted.push(
            admit_for(backend, &create(), "client-a", "tenant-a")
                .await?
                .call_id,
        );
        fixture.clock().advance(Duration::from_millis(1))?;
    }
    let other_op = admit_for(backend, &refund(), "client-a", "tenant-a").await?;
    let filter = of_op(create(), None);

    let first = backend.calls(filter.clone(), first_page(limit(2))).await?;
    let expected = by_call_id(admitted);
    assert_eq!(
        ids(&first.items),
        expected.iter().take(2).copied().collect::<Vec<_>>(),
        "a page holds at most its limit, from the first call id"
    );
    assert_eq!(
        first.next,
        expected.get(1).map(|last| cursor(&last.to_string())),
        "a page with more after it hands out the call id of its last item as the cursor"
    );
    assert_eq!(
        all_pages(backend, &filter, 2).await?,
        expected,
        "following the cursors lists every matching call once, in order"
    );
    assert_eq!(
        all_pages(backend, &filter, 5).await?,
        expected,
        "a page exactly as long as the listing has no cursor after it"
    );
    let mut every_call = expected.clone();
    every_call.push(other_op.call_id);
    assert_eq!(
        all_pages(backend, &CallFilter::default(), 1).await?,
        by_call_id(every_call),
        "pages of one call list every call once, in order"
    );
    assert_eq!(
        ids(&backend
            .calls(
                filter.clone(),
                Page {
                    after: Some(cursor(&other_op.call_id.to_string())),
                    limit: limit(100),
                }
            )
            .await?
            .items),
        expected
            .iter()
            .filter(|call_id| **call_id > other_op.call_id)
            .copied()
            .collect::<Vec<_>>(),
        "a cursor is a position: any call id resumes after it, listed or not"
    );

    let rejected = backend
        .calls(
            filter,
            Page {
                after: Some(cursor("not-a-call-id")),
                limit: limit(10),
            },
        )
        .await;
    assert!(
        matches!(rejected, Err(BackendError::Invalid { .. })),
        "a cursor that is no call id is invalid: {rejected:?}"
    );
    Ok(())
}

pub async fn f368_calls_since_a_time_lists_the_calls_admitted_at_or_after_it_and_no_earlier_one<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let first = admit_for(backend, &create(), "client-a", "tenant-a").await?;
    fixture.clock().advance(Duration::from_millis(1))?;
    let second_at = backend.now().await?;
    let second = admit_for(backend, &create(), "client-a", "tenant-a").await?;
    fixture.clock().advance(Duration::from_millis(1))?;
    let third = admit_for(backend, &refund(), "client-a", "tenant-a").await?;
    let since = |at: Ts, op: Option<OpId>| CallFilter {
        op,
        since: Some(at),
        ..CallFilter::default()
    };
    let listing = |filter: CallFilter| backend.calls(filter, first_page(limit(100)));

    assert_eq!(
        ids(&listing(since(conformance_start(), None)).await?.items),
        by_call_id(vec![first.call_id, second.call_id, third.call_id]),
        "a call admitted at the time it is listed since is listed"
    );
    assert_eq!(
        ids(&listing(since(second_at, None)).await?.items),
        by_call_id(vec![second.call_id, third.call_id]),
        "a listing since a time includes the calls admitted at that time and nothing before"
    );
    assert_eq!(
        ids(
            &listing(since(later(second_at, Duration::from_micros(1)), None))
                .await?
                .items
        ),
        vec![third.call_id],
        "one microsecond later leaves out the call admitted at that time"
    );
    assert_eq!(
        ids(&listing(since(second_at, Some(create()))).await?.items),
        vec![second.call_id],
        "since narrows with the other fields of the filter"
    );
    assert_eq!(
        ids(
            &listing(since(later(second_at, Duration::from_secs(60)), None))
                .await?
                .items
        ),
        Vec::<CallId>::new(),
        "a time after every admission lists nothing"
    );
    assert_eq!(
        all_pages(backend, &since(second_at, None), 1).await?,
        by_call_id(vec![second.call_id, third.call_id]),
        "pages of one call list the calls since a time once each"
    );
    Ok(())
}

const A_WAIT: Duration = Duration::from_secs(5);
const BEYOND_ONE_PAGE: usize = 101;

async fn waiting_for_a_responder<B: Backend>(
    backend: &FaultyBackend<B>,
    op: &OpId,
) -> Result<NewCall, ConformanceError> {
    let call = admit_for(backend, op, "client-a", "tenant-a").await?;
    backend
        .wait_one(&call.call_id, later(conformance_start(), A_WAIT), None)
        .await?;
    Ok(call)
}

pub async fn f195_calls_lists_the_calls_waiting_for_the_responder_of_an_op_page_by_page<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut waiting = Vec::new();
    for _ in 0..BEYOND_ONE_PAGE {
        waiting.push(waiting_for_a_responder(backend, &create()).await?.call_id);
    }
    let waiting = by_call_id(waiting);
    let other_op = waiting_for_a_responder(backend, &refund()).await?;
    admit_for(backend, &create(), "client-a", "tenant-a").await?;
    let cancelled = waiting_for_a_responder(backend, &create()).await?;
    cancel(backend, &cancelled).await?;
    let retried = waiting_for_a_responder(backend, &create()).await?;
    fixture.clock().set(later(conformance_start(), A_WAIT))?;
    backend
        .resolve(Resolve {
            reason: ResolveReason::Fail {
                outcome: decided(OutcomeCode::NoResponders, ""),
            },
            target: ResolveTarget::Unclaimed {
                call_id: retried.call_id,
                attempt: number(1),
            },
            next: Next::RetryAt(later(conformance_start(), A_WAIT)),
        })
        .await?;
    let dispatched = waiting_for_a_responder(backend, &create()).await?;
    backend
        .dispatch(
            &dispatched.call_id,
            dispatch_to(&group("default"), later(conformance_start(), A_WAIT)),
        )
        .await?;

    let (first_hundred, last) = waiting
        .split_at_checked(100)
        .ok_or(ConformanceError::Setup {
            what: "a hundred and one waiting calls",
        })?;
    let filter = of_op(create(), Some(StateFilter::Is(CallState::Waiting)));
    let first = backend
        .calls(filter.clone(), first_page(limit(100)))
        .await?;
    assert_eq!(
        ids(&first.items),
        first_hundred,
        "the first page holds the first hundred waiting calls of the op by call id"
    );
    let after = first.next.ok_or(ConformanceError::Setup {
        what: "a hundred and one calls leave a next page",
    })?;
    let second = backend
        .calls(
            filter.clone(),
            Page {
                after: Some(after),
                limit: limit(100),
            },
        )
        .await?;
    assert_eq!(
        (ids(&second.items), second.next),
        (last.to_vec(), None),
        "the second page holds the last one: no call that left WAITING, no admitted call, and no other op's"
    );
    assert_eq!(
        ids(&backend
            .calls(
                of_op(refund(), Some(StateFilter::Is(CallState::Waiting))),
                first_page(limit(100))
            )
            .await?
            .items),
        vec![other_op.call_id],
        "another op lists its own waiting call"
    );
    assert_eq!(
        all_pages(backend, &filter, 7).await?,
        waiting,
        "pages of any size list the same calls"
    );
    Ok(())
}
