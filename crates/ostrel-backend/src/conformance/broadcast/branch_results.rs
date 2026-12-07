//! The results of a Broadcast's branches as they stand while the call runs: the branches that ended, with the
//! response of each `OK`, in the order of the dispatch, until the decision fixes the snapshot `Final` carries.

use ostrel_proto::identifiers::{CallId, NodeId};
use ostrel_proto::ostrel::gateway::v1::{BranchResult, Executed, OutcomeCode};

use super::super::dedup::{TERMS, keyed_with};
use super::super::events::next_event;
use super::super::retrying::{BACKOFF, claim_one};
use super::super::samples::{
    ATTEMPT_LEASE_TTL, claim_request, dispatch_to, group, later, new_call, op, registration,
    session,
};
use super::super::scenarios::{app_error, ok_result};
use super::{
    Fleet, alerts, as_broadcast, branch, broadcast_call, collect_cancelled, of_branch, result_of,
    retry_branch, start, start_call,
};
use crate::conformance::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::types::{Channel, CollectRule, DedupRecordState, Event, Next};
use crate::{Backend, BackendError};

async fn read<B: Backend>(
    backend: &B,
    call_id: &CallId,
) -> Result<Option<Vec<BranchResult>>, BackendError> {
    backend.branch_results(call_id).await
}

fn ended(fleet_id: CallId, name: &str, payload: &str) -> BranchResult {
    result_of(
        name,
        of_branch(fleet_id, OutcomeCode::Ok, Executed::Yes, 1),
        payload,
    )
}

pub async fn f232_the_results_of_the_branches_that_ended_are_readable_while_the_broadcast_runs_in_the_order_of_the_dispatch<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us", "ap"], CollectRule::All).await?;
    let id = fleet.call_id();
    assert_eq!(
        read(backend, &id).await?,
        Some(Vec::new()),
        "a Broadcast whose branches are all queued has no ended branch"
    );
    fleet.claim_all(backend, &["eu", "ap"]).await?;
    assert_eq!(
        read(backend, &id).await?,
        Some(Vec::new()),
        "a branch that runs, and one that waits in its queue, are not ended"
    );

    fleet.finish(backend, "ap", ok_result("a")).await?;
    assert_eq!(
        read(backend, &id).await?,
        Some(vec![ended(id, "ap", "a")]),
        "the branch that ended is read with its group, its outcome and its response"
    );

    fleet.finish(backend, "eu", app_error(false)).await?;
    let record = fleet.record(backend).await?;
    let failed = branch(&record, "eu")?.outcome.clone();
    assert_eq!(
        read(backend, &id).await?,
        Some(vec![
            BranchResult {
                group: "eu".to_owned(),
                outcome: failed,
                payload: Vec::new(),
            },
            ended(id, "ap", "a"),
        ]),
        "the ended branches come in the order of the dispatch, whatever the order of their ends; a branch that \
         did not answer carries no response, and the branch still queued is not read"
    );
    assert_eq!(
        record.decided_outcome, None,
        "the Broadcast is still undecided, so the read is of branches as they end"
    );
    Ok(())
}

pub async fn f233_a_branch_that_retried_is_read_once_with_its_final_outcome_and_not_while_it_backs_off<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us"], CollectRule::All).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu", "us"]).await?;
    let retry_at = later(conformance_start(), BACKOFF);
    backend
        .complete(
            &fleet.attempt("eu", 1),
            app_error(true),
            Next::RetryAt(retry_at),
        )
        .await?;
    assert_eq!(
        read(backend, &id).await?,
        Some(Vec::new()),
        "a branch whose attempt ended and backs off for a retry has not ended"
    );

    fixture.clock().set(retry_at)?;
    backend
        .dispatch(&id, retry_branch("eu", 2, fleet.call.deadline))
        .await?;
    claim_one(
        backend,
        fleet.responder("eu")?,
        "eu-second",
        ATTEMPT_LEASE_TTL,
    )
    .await?;
    assert_eq!(
        read(backend, &id).await?,
        Some(Vec::new()),
        "nor has a branch whose retry runs"
    );

    backend
        .complete(&fleet.attempt("eu", 2), ok_result("again"), Next::Final)
        .await?;
    let record = fleet.record(backend).await?;
    let outcome = branch(&record, "eu")?.outcome.clone();
    assert_eq!(
        outcome,
        Some(of_branch(id, OutcomeCode::Ok, Executed::Yes, 2)),
        "the branch ended with its second attempt"
    );
    assert_eq!(
        read(backend, &id).await?,
        Some(vec![BranchResult {
            group: "eu".to_owned(),
            outcome,
            payload: b"again".to_vec(),
        }]),
        "the branch that retried is read once, with its final outcome and the response of its winning attempt"
    );
    Ok(())
}

pub async fn f234_once_the_collect_is_decided_the_read_is_the_decided_snapshot_which_a_late_result_does_not_change<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us", "ap"], CollectRule::FirstOk).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu", "us"]).await?;
    fleet.finish(backend, "eu", ok_result("e")).await?;

    let record = fleet.record(backend).await?;
    let decided = record
        .decided_outcome
        .clone()
        .ok_or(ConformanceError::Setup {
            what: "the first OK decides a FIRST_OK Broadcast",
        })?;
    let read_now = read(backend, &id).await?.unwrap_or_default();
    assert_eq!(
        read_now, decided.branches,
        "after the decision the read is the snapshot the decision fixed, with every branch"
    );
    assert_eq!(
        read_now.first(),
        Some(&ended(id, "eu", "e")),
        "the winning branch, with its response"
    );
    assert_eq!(
        read_now.get(1),
        Some(&result_of(
            "us",
            collect_cancelled(id, Executed::Unknown, 1),
            ""
        )),
        "the branch that was running is read as the outcome it takes when its attempt ends"
    );
    assert_eq!(
        read_now
            .get(2)
            .and_then(|result| result.outcome.as_ref())
            .map(|outcome| outcome.detail_code.clone()),
        Some("COLLECT_SATISFIED".to_owned()),
        "the branch cancelled by the collect before it was claimed is read CANCELLED/COLLECT_SATISFIED"
    );

    fleet.finish(backend, "us", ok_result("late")).await?;
    assert_eq!(
        read(backend, &id).await?,
        Some(decided.branches.clone()),
        "a result that arrives after the decision is not in the snapshot"
    );
    let completed = backend.result(&id).await?;
    assert_eq!(
        completed.map(|stored| stored.branches),
        Some(decided.branches),
        "and after completion the read still agrees with what Final carries"
    );
    Ok(())
}

pub async fn f235_a_call_that_is_not_a_dispatched_broadcast_has_no_ended_branch_and_an_unknown_call_has_no_record<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    assert_eq!(
        read(backend, &CallId::generate()).await?,
        None,
        "an unknown call has no record to read"
    );

    let head = broadcast_call(conformance_start());
    backend.admit(head.clone()).await?;
    assert_eq!(
        read(backend, &head.call_id).await?,
        Some(Vec::new()),
        "a Broadcast not dispatched yet has no branch"
    );

    let unicast = new_call(&op("acme.orders.v1.Orders/Create"), conformance_start());
    let responder = registration(
        &session("unicast-session"),
        NodeId::generate(),
        &group("eu"),
        std::slice::from_ref(&unicast.op),
    );
    backend.register(responder.clone()).await?;
    backend.admit(unicast.clone()).await?;
    backend
        .dispatch(
            &unicast.call_id,
            dispatch_to(&group("eu"), unicast.deadline),
        )
        .await?;
    let claimed = backend
        .claim_invocations(claim_request(&responder, "unicast-claim", 1))
        .await?;
    let attempt = claimed
        .first()
        .map(|invocation| invocation.attempt_ref.clone())
        .ok_or(ConformanceError::Setup {
            what: "the responder claims the unicast call",
        })?;
    assert_eq!(
        read(backend, &unicast.call_id).await?,
        Some(Vec::new()),
        "a unicast call that runs has no branch to report"
    );
    backend
        .complete(&attempt, ok_result("done"), Next::Final)
        .await?;
    assert_eq!(
        read(backend, &unicast.call_id).await?,
        Some(Vec::new()),
        "nor has a unicast call that ended: its response is its result's"
    );
    Ok(())
}

pub async fn f236_a_response_over_the_cached_result_limit_is_read_whole_and_a_branch_end_announces_itself_on_the_call_channel<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let limit = usize::try_from(TERMS.max_cached_result_bytes).map_err(
        |_too_large: std::num::TryFromIntError| ConformanceError::Setup {
            what: "the cache limit of the terms fits in memory",
        },
    )?;
    for length in [limit, limit + 1] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let call = as_broadcast(keyed_with(
            &alerts(),
            conformance_start(),
            ("scope", "key"),
            "request",
            TERMS,
        ));
        let fleet: Fleet = start_call(&fixture, call, &["eu", "us"], CollectRule::All).await?;
        let id = fleet.call_id();
        fleet.claim_all(backend, &["eu", "us"]).await?;
        let mut events = backend.subscribe(&[Channel::Call(id)]).await?;

        let payload = "x".repeat(length);
        fleet.finish(backend, "eu", ok_result(&payload)).await?;
        assert_eq!(
            read(backend, &id).await?,
            Some(vec![ended(id, "eu", &payload)]),
            "a response of {length} bytes is read whole, whatever the limit of {limit} bytes caches"
        );
        assert_eq!(
            next_event(&mut events).await?,
            Event::CallChanged {
                call_id: id,
                state: crate::types::CallState::Running,
            },
            "the end of a branch that leaves the call running announces the call's change"
        );
        fleet.finish(backend, "us", ok_result(&payload)).await?;
        let record = backend.dedup_record(&alerts(), "scope", "key").await?;
        assert_eq!(
            record.map(|record| record.state),
            Some(DedupRecordState::Completed { cached: false }),
            "the results together are over the limit, so the Dedup Record does not cache them"
        );
        assert_eq!(
            read(backend, &id).await?.map(|results| results.len()),
            Some(2),
            "yet the call keeps the results of its branches"
        );
    }
    Ok(())
}
