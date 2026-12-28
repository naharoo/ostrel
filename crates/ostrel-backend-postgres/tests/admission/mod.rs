//! Admission against a real server: what a call leaves behind, what a second send of it finds, and how the quotas
//! and the Dedup Record decide, with the exact rows each decision writes.

use std::time::Duration;

use crate::contention::rig;
use bytes::Bytes;
use ostrel_backend::types::{
    Admission, BranchRecord, CallMove, CallRecord, CallState, DedupRecordState, DedupSpec,
    ForwardedToken, LedTo, Made, Moved, NewCall, QuotaCheck, SpanId, Transition, quota_key_hash,
};
use ostrel_backend::{Backend, BackendError, BoxError};
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_gateway_proto::ostrel::{Delivery, Dispatch};
use ostrel_proto::ostrel::internal::v1::policy_snapshot::Idempotency;
use ostrel_proto::ostrel::internal::v1::policy_snapshot::idempotency::Source;
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};
use ostrel_values::Ts;

const OP: &str = "acme.orders.v1.Orders/Create";
pub(crate) const START: i64 = 1_700_000_000_000_000;
const GRACE: Duration = Duration::from_secs(5);

pub(crate) fn at(micros: i64) -> Result<Ts, BoxError> {
    Ok(Ts::try_from(micros)?)
}

/// The deadline of `call` when it is admitted at [`START`], the time the rigs start at.
pub(crate) fn deadline_of(call: &NewCall) -> Result<Ts, BoxError> {
    at(START + i64::try_from(call.timeout.as_micros())?)
}

/// What the Backend answers to `call` made at [`START`], the time the rigs start at.
pub(crate) fn admission_of(call: &NewCall, made: Made) -> Result<Admission, BoxError> {
    Ok(Admission::Admitted {
        call_id: call.call_id,
        made,
        admitted_at: at(START)?,
        deadline: deadline_of(call)?,
    })
}

pub(crate) fn call(token: Option<&'static [u8]>) -> Result<NewCall, BoxError> {
    let call_id = CallId::generate();
    let op: OpId = OP.parse()?;
    Ok(NewCall {
        call_id,
        op: op.clone(),
        record: CallRecordInit {
            call_id: call_id.to_string(),
            op_id: op.to_string(),
            contract: op.package().to_string(),
            revision: 1,
            content_hash: format!("sha256:{:064x}", 1),
            exchange_pattern: ExchangePattern::RequestResponse.into(),
            policy: Some(PolicySnapshot {
                dispatch: Dispatch::Unicast.into(),
                delivery: Delivery::AtMostOnce.into(),
                timeout_ms: 60_000,
                result_retention_ms: 86_400_000,
                idempotency: Some(Idempotency {
                    window_ms: 600_000,
                    max_cached_result_bytes: 1_024,
                    source: Some(Source::KeyHeader(true)),
                    ..Idempotency::default()
                }),
                ..PolicySnapshot::default()
            }),
            tenant: "tenant-a".to_owned(),
            scope: "client-a".to_owned(),
            client_id: "client-a".to_owned(),
            idempotency_key: "key-1".to_owned(),
            request: format!("request of {call_id}").into_bytes(),
            ..CallRecordInit::default()
        },
        forwarded_token: token.map(|token| ForwardedToken::new(Bytes::from_static(token))),
        timeout: Duration::from_secs(60),
        dispatch_grace: GRACE,
        dedup: None,
        quotas: Vec::new(),
        span_id: SpanId::try_from([1, 2, 3, 4, 5, 6, 7, 8])?,
    })
}

pub(crate) fn keyed(request: u8) -> Result<NewCall, BoxError> {
    let op: OpId = OP.parse()?;
    let mut keyed = call(None)?;
    keyed.dedup = Some(DedupSpec::of("client-a", "key-1", [request; 32]));
    keyed.op = op;
    Ok(keyed)
}

pub(crate) fn rate(name: &str) -> QuotaCheck {
    QuotaCheck::Rate {
        name: name.to_owned(),
        key_hash: quota_key_hash(name, "tenant-a"),
        rate_per_second: 1.0,
        burst: 1,
    }
}

pub(crate) fn slots(name: &str, max_in_flight: u32) -> QuotaCheck {
    QuotaCheck::Concurrency {
        name: name.to_owned(),
        key_hash: quota_key_hash(name, "tenant-a"),
        max_in_flight,
    }
}

#[tokio::test]
async fn an_admitted_call_is_read_back_as_it_was_admitted_in_the_admitted_state_with_its_one_branch()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let admitted = call(Some(b"user-token"))?;

    let admission = rig.backend.admit(admitted.clone()).await?;

    assert_eq!(admission, admission_of(&admitted, Made::New)?);
    assert_eq!(
        rig.backend.call(&admitted.call_id).await?,
        Some(CallRecord {
            init: admitted.record.clone(),
            forwarded_token: admitted.forwarded_token.clone(),
            dedup: None,
            admitted_at: at(START)?,
            deadline: deadline_of(&admitted)?,
            wait_until: None,
            state: CallState::Admitted,
            cancel: None,
            collect: None,
            branches: vec![BranchRecord {
                branch: Branch::Unicast,
                state: CallState::Admitted,
                current_attempt: AttemptNumber::FIRST,
                retries: 0,
                redeliveries: 0,
                pending_outcome: None,
                outcome: None,
                attempts: Vec::new(),
                queued_group: None,
                passed_over: Vec::new(),
                dispatched: Vec::new(),
                scheduled_retries: Vec::new(),
            }],
            decided_outcome: None,
            progress: None,
            outcome: None,
            expires_at: None,
            span_id: admitted.span_id,
        })
    );
    assert_eq!(rig.backend.call(&CallId::generate()).await?, None);
    Ok(())
}

#[tokio::test]
async fn a_call_sent_again_is_a_replay_and_another_record_under_its_id_is_refused_changing_nothing()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let admitted = call(None)?;
    rig.backend.admit(admitted.clone()).await?;
    let mut other = admitted.clone();
    other.record.tenant = "tenant-b".to_owned();

    let replay = rig.backend.admit(admitted.clone()).await?;
    let refused = rig.backend.admit(other).await;

    assert_eq!(replay, admission_of(&admitted, Made::Replay)?);
    assert!(
        matches!(&refused, Err(BackendError::Conflict { detail }) if *detail == format!("call {} is already admitted as another call", admitted.call_id)),
        "{refused:?}"
    );
    assert_eq!(
        rig.count(&format!("SELECT count(*) FROM \"{}\".calls", rig.schema))
            .await?,
        1
    );
    Ok(())
}

#[tokio::test]
async fn a_rate_quota_refuses_the_call_after_its_burst_with_the_time_to_wait_and_admits_it_again_when_that_has_passed()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let mut first = call(None)?;
    first.quotas = vec![rate("per_tenant")];
    let mut second = call(None)?;
    second.quotas = vec![rate("per_tenant")];
    rig.backend.admit(first).await?;

    let refused = rig.backend.admit(second.clone()).await?;
    rig.clock.advance(Duration::from_millis(400))?;
    let still_refused = rig.backend.admit(second.clone()).await?;
    rig.clock.advance(Duration::from_millis(600))?;
    let admitted = rig.backend.admit(second.clone()).await?;

    assert_eq!(
        refused,
        Admission::Throttled {
            quota: "per_tenant".to_owned(),
            retry_after: Duration::from_secs(1)
        }
    );
    assert_eq!(
        still_refused,
        Admission::Throttled {
            quota: "per_tenant".to_owned(),
            retry_after: Duration::from_millis(600)
        }
    );
    let admitted_at = START + 1_000_000;
    assert_eq!(
        admitted,
        Admission::Admitted {
            call_id: second.call_id,
            made: Made::New,
            admitted_at: at(admitted_at)?,
            deadline: at(admitted_at + i64::try_from(second.timeout.as_micros())?)?,
        }
    );
    Ok(())
}

#[tokio::test]
async fn two_quotas_that_share_a_key_are_invalid_and_write_nothing_so_the_functions_never_meet_one_key_twice()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let mut twice = call(None)?;
    twice.quotas = vec![rate("per_tenant"), rate("per_tenant")];

    let refused = rig.backend.admit(twice.clone()).await;

    assert!(
        matches!(&refused, Err(BackendError::Invalid { detail })
            if *detail == format!("call {} names quota \"per_tenant\" twice for one key", twice.call_id)),
        "{refused:?}"
    );
    for table in ["calls", "quota_rates"] {
        assert_eq!(
            rig.count(&format!("SELECT count(*) FROM \"{}\".{table}", rig.schema))
                .await?,
            0,
            "{table}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_concurrency_quota_refuses_the_call_beyond_its_limit_writing_nothing_for_it()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let mut first = call(None)?;
    first.quotas = vec![slots("in_flight", 1)];
    let mut second = call(None)?;
    second.quotas = vec![slots("in_flight", 1)];
    rig.backend.admit(first).await?;

    let refused = rig.backend.admit(second.clone()).await?;

    assert_eq!(
        refused,
        Admission::Throttled {
            quota: "in_flight".to_owned(),
            retry_after: Duration::ZERO
        }
    );
    assert_eq!(rig.backend.call(&second.call_id).await?, None);
    assert_eq!(
        rig.count(&format!(
            "SELECT count(*) FROM \"{}\".quota_slots",
            rig.schema
        ))
        .await?,
        1
    );
    Ok(())
}

#[tokio::test]
async fn a_call_that_claims_a_taken_dedup_record_attaches_to_its_call_or_conflicts_and_is_answered_the_same_when_sent_again()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let original = keyed(7)?;
    let attaching = keyed(7)?;
    let conflicting = keyed(8)?;
    rig.backend.admit(original.clone()).await?;

    let attached = rig.backend.admit(attaching.clone()).await?;
    let conflict = rig.backend.admit(conflicting.clone()).await?;
    let attached_again = rig.backend.admit(attaching.clone()).await?;

    assert_eq!(
        attached,
        Admission::Attached {
            call_id: original.call_id,
            record_state: DedupRecordState::InFlight,
            made: Made::New
        }
    );
    assert_eq!(
        conflict,
        Admission::Conflict {
            call_id: original.call_id,
            made: Made::New
        }
    );
    assert_eq!(
        attached_again,
        Admission::Attached {
            call_id: original.call_id,
            record_state: DedupRecordState::InFlight,
            made: Made::Replay
        }
    );
    assert_eq!(rig.backend.call(&attaching.call_id).await?, None);
    assert_eq!(
        rig.count(&format!("SELECT count(*) FROM \"{}\".calls", rig.schema))
            .await?,
        1
    );
    Ok(())
}

#[tokio::test]
async fn a_deadline_beyond_the_time_range_is_refused_as_invalid_and_writes_nothing()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let mut beyond = call(None)?;
    beyond.timeout = Duration::from_micros(
        (ostrel_backend::types::MAX_BACKEND_TIME_MICROS + 1 - START).unsigned_abs(),
    );

    let refused = rig.backend.admit(beyond.clone()).await;

    assert!(
        matches!(&refused, Err(BackendError::Invalid { detail }) if detail.contains("beyond the backend time range")),
        "{refused:?}"
    );
    assert_eq!(rig.backend.call(&beyond.call_id).await?, None);
    Ok(())
}

#[tokio::test]
async fn a_dedup_record_in_flight_whose_call_is_gone_is_not_held_and_the_next_keyed_call_takes_it()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let lost = keyed(7)?;
    let successor = keyed(7)?;
    rig.backend.admit(lost.clone()).await?;
    crate::support::administer(
        rig.running.admin_url(),
        &format!(
            "DELETE FROM \"{}\".calls WHERE call_id = '{}'",
            rig.schema, lost.call_id
        ),
    )
    .await?;

    let admission = rig.backend.admit(successor.clone()).await?;

    assert_eq!(admission, admission_of(&successor, Made::New)?);
    assert_eq!(
        rig.count(&format!(
            "SELECT count(*) FROM \"{}\".dedup_records WHERE call_id = '{}'",
            rig.schema, successor.call_id
        ))
        .await?,
        1
    );
    Ok(())
}

fn waiting_moved(admitted: &NewCall, left: CallState, made: Made) -> Result<Moved, BoxError> {
    Ok(Moved {
        made,
        call: CallMove {
            op: admitted.op.clone(),
            exchange_pattern: ExchangePattern::RequestResponse,
            admitted_at: at(START)?,
            left,
            entered: CallState::Waiting,
            outcome: None,
            led_to: LedTo::Nothing,
            sampled: false,
            trace_id: None,
        },
        attempts: Vec::new(),
    })
}

async fn expiry_due(
    rig: &crate::contention::Rig,
    kind: &str,
    call_id: &CallId,
) -> Result<i64, BoxError> {
    rig.count(&format!(
        "SELECT coalesce(sum(due_at), -1)::bigint FROM \"{}\".expiry WHERE kind = '{kind}' AND subject = '{call_id}'",
        rig.schema
    ))
    .await
}

#[tokio::test]
async fn a_wait_moves_an_admitted_call_to_waiting_trading_its_dispatch_entry_for_a_wait_entry_at_the_recheck()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let admitted = call(None)?;
    rig.backend.admit(admitted.clone()).await?;
    let until = at(START + 30_000_000)?;
    let recheck = at(START + 10_000_000)?;
    assert_eq!(
        expiry_due(&rig, "Dispatch", &admitted.call_id).await?,
        START + 5_000_000
    );

    let waited = rig
        .backend
        .wait_one(&admitted.call_id, until, Some(recheck))
        .await?;

    assert_eq!(
        waited,
        Transition::Applied(waiting_moved(&admitted, CallState::Admitted, Made::New)?)
    );
    let record = rig
        .backend
        .call(&admitted.call_id)
        .await?
        .ok_or("no call")?;
    assert_eq!(record.state, CallState::Waiting);
    assert_eq!(record.wait_until, Some(until));
    assert_eq!(
        record
            .branches
            .iter()
            .map(|branch| branch.state)
            .collect::<Vec<_>>(),
        vec![CallState::Waiting]
    );
    assert_eq!(expiry_due(&rig, "Dispatch", &admitted.call_id).await?, -1);
    assert_eq!(
        expiry_due(&rig, "Wait", &admitted.call_id).await?,
        START + 10_000_000
    );
    Ok(())
}

#[tokio::test]
async fn a_wait_sent_again_is_a_replay_and_one_for_another_end_schedules_the_waiting_call_again()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let admitted = call(None)?;
    rig.backend.admit(admitted.clone()).await?;
    let until = at(START + 30_000_000)?;
    rig.backend.wait_one(&admitted.call_id, until, None).await?;

    let replay = rig.backend.wait_one(&admitted.call_id, until, None).await?;
    let again = rig
        .backend
        .wait_one(&admitted.call_id, at(START + 40_000_000)?, None)
        .await?;

    assert_eq!(
        replay,
        Transition::Applied(waiting_moved(&admitted, CallState::Waiting, Made::Replay)?)
    );
    assert_eq!(
        again,
        Transition::Applied(waiting_moved(&admitted, CallState::Waiting, Made::New)?)
    );
    assert_eq!(
        expiry_due(&rig, "Wait", &admitted.call_id).await?,
        START + 40_000_000
    );
    Ok(())
}

#[tokio::test]
async fn a_wait_for_a_call_that_is_unknown_is_stale_and_one_the_call_cannot_keep_is_invalid_changing_nothing()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let admitted = call(None)?;
    rig.backend.admit(admitted.clone()).await?;
    let beyond_deadline = at(START + 60_000_001)?;
    let recheck_after_end = rig
        .backend
        .wait_one(
            &admitted.call_id,
            at(START + 10_000_000)?,
            Some(at(START + 20_000_000)?),
        )
        .await;
    let beyond_range = at(ostrel_backend::types::MAX_BACKEND_TIME_MICROS + 1)?;

    let unknown = rig
        .backend
        .wait_one(&CallId::generate(), at(START + 10_000_000)?, None)
        .await?;
    let late = rig
        .backend
        .wait_one(&admitted.call_id, beyond_deadline, None)
        .await;
    let out_of_range = rig
        .backend
        .wait_one(&admitted.call_id, beyond_range, None)
        .await;

    assert_eq!(unknown, Transition::Stale);
    assert!(
        matches!(&late, Err(BackendError::Invalid { detail }) if *detail == format!(
            "the wait of call {} ends at {beyond_deadline}, after its deadline {}", admitted.call_id, deadline_of(&admitted)?)),
        "{late:?}"
    );
    assert!(
        matches!(&recheck_after_end, Err(BackendError::Invalid { detail }) if detail.contains("is after the end of its wait")),
        "{recheck_after_end:?}"
    );
    assert!(
        matches!(&out_of_range, Err(BackendError::Invalid { detail }) if detail.contains("beyond the backend time range")),
        "{out_of_range:?}"
    );
    assert_eq!(
        rig.backend
            .call(&admitted.call_id)
            .await?
            .ok_or("no call")?
            .state,
        CallState::Admitted
    );
    Ok(())
}

#[tokio::test]
async fn a_wait_that_ends_exactly_at_the_deadline_of_its_call_is_applied() -> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let admitted = call(None)?;
    rig.backend.admit(admitted.clone()).await?;

    let waited = rig
        .backend
        .wait_one(&admitted.call_id, deadline_of(&admitted)?, None)
        .await?;

    assert_eq!(
        waited,
        Transition::Applied(waiting_moved(&admitted, CallState::Admitted, Made::New)?)
    );
    Ok(())
}

#[tokio::test]
async fn a_wait_with_the_end_it_has_but_another_recheck_is_not_a_replay_and_moves_the_wait_entry()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let admitted = call(None)?;
    rig.backend.admit(admitted.clone()).await?;
    let until = at(START + 30_000_000)?;
    rig.backend
        .wait_one(&admitted.call_id, until, Some(at(START + 10_000_000)?))
        .await?;

    let moved = rig
        .backend
        .wait_one(&admitted.call_id, until, Some(at(START + 20_000_000)?))
        .await?;

    assert_eq!(
        moved,
        Transition::Applied(waiting_moved(&admitted, CallState::Waiting, Made::New)?)
    );
    assert_eq!(
        expiry_due(&rig, "Wait", &admitted.call_id).await?,
        START + 20_000_000
    );
    Ok(())
}

#[tokio::test]
async fn a_wait_for_a_call_that_is_already_queued_is_stale_and_changes_nothing()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let admitted = call(None)?;
    rig.backend.admit(admitted.clone()).await?;
    crate::support::administer(
        rig.running.admin_url(),
        &format!(
            "UPDATE \"{}\".calls SET state = 'QUEUED' WHERE call_id = '{}'",
            rig.schema, admitted.call_id
        ),
    )
    .await?;

    let waited = rig
        .backend
        .wait_one(&admitted.call_id, at(START + 30_000_000)?, None)
        .await?;

    assert_eq!(waited, Transition::Stale);
    assert_eq!(expiry_due(&rig, "Wait", &admitted.call_id).await?, -1);
    Ok(())
}
