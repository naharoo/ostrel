//! The stream channels of a streaming call: numbered items, credit grants in items and bytes, the end marker,
//! reading, the idle entry, the announcement of activity and the sweep.

mod forwarded_token;

pub use self::forwarded_token::f352_a_forwarded_token_is_deleted_when_a_stream_resolution_ends_the_call;

use std::time::Duration;

use bytes::Bytes;
use ostrel_gateway_proto::identifiers::{CallId, NodeId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    ExchangePattern, Executed, Outcome, OutcomeCode, RejectReason,
};
use ostrel_proto::ostrel::internal::v1::policy_snapshot;

use super::event_stream::heartbeat;
use super::events::{await_event, next_event};
use super::retrying::{by_id, cancel_request, of_attempt, of_call};
use super::samples::{
    ATTEMPT_LEASE_TTL, claim_request, dispatch_to, earlier, group, later, new_call, node, op,
    registration, session, subjects,
};
use super::scenarios::{
    CLAIM_TTL, GROUP, call_outcome, ok_result, record_of, run, stopping_record, with_detail_code,
};
use super::{BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend};
use crate::types::{
    AppendResult, CallState, Channel, ClaimId, Event, EventStream, ExpiryKind, ExpirySubject,
    NewCall, Next, Resolve, ResolveReason, ResolveTarget, StreamDirection, StreamItem, StreamRef,
    StreamState, SweepKind, Transition,
};
use crate::{Backend, BackendError};

/// How long a streaming call may go without an item, as its policy says.
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a streaming call may take from its admission: far beyond what any test here moves the clock.
const CALL_DEADLINE: Duration = Duration::from_hours(1);

/// How long the channels of a call that ended are kept.
const STREAM_RETENTION: Duration = Duration::from_secs(60);

const NODE_TTL: Duration = Duration::from_secs(15);

const ONE_MICROSECOND: Duration = Duration::from_micros(1);

fn chat() -> OpId {
    op("acme.chat.v1.Chat/Talk")
}

/// A new call of a streaming op with the given pattern, admitted at `admitted_at`, whose policy has an idle
/// timeout of [`IDLE_TIMEOUT`].
#[expect(
    clippy::expect_used,
    reason = "a sample call always has a policy snapshot"
)]
fn streaming_call(
    pattern: ExchangePattern,
    admitted_at: ostrel_gateway_proto::identifiers::Ts,
) -> NewCall {
    let mut call = new_call(&chat(), admitted_at);
    call.deadline = later(admitted_at, CALL_DEADLINE);
    call.record.exchange_pattern = pattern.into();
    call.record
        .policy
        .as_mut()
        .expect("a sample call always has a policy snapshot")
        .stream = Some(policy_snapshot::Stream {
        window_items: 8,
        window_bytes: 4096,
        max_item_bytes: 1024,
        max_items: None,
        idle_timeout_ms: u64::try_from(IDLE_TIMEOUT.as_millis()).unwrap_or(u64::MAX),
        validate_items: true,
    });
    call
}

/// A channel call admitted now: both directions exist.
async fn admitted_channel_call<B: Backend>(
    backend: &FaultyBackend<B>,
) -> Result<NewCall, ConformanceError> {
    let call = streaming_call(ExchangePattern::Channel, backend.now().await?);
    backend.admit(call.clone()).await?;
    Ok(call)
}

fn up(call: &NewCall) -> StreamRef {
    StreamRef {
        call_id: call.call_id,
        direction: StreamDirection::Up,
    }
}

fn down(call: &NewCall) -> StreamRef {
    StreamRef {
        call_id: call.call_id,
        direction: StreamDirection::Down,
    }
}

fn item(seq: u64, text: &str) -> StreamItem {
    StreamItem::Item {
        seq,
        payload: Bytes::copy_from_slice(text.as_bytes()),
        charged: u64::try_from(text.len()).unwrap_or(u64::MAX),
    }
}

fn charged_item(seq: u64, text: &str, charged: u64) -> StreamItem {
    StreamItem::Item {
        seq,
        payload: Bytes::copy_from_slice(text.as_bytes()),
        charged,
    }
}

fn end(seq: u64) -> StreamItem {
    StreamItem::End { seq }
}

fn activity(call_id: CallId, direction: StreamDirection) -> Event {
    Event::StreamActivity {
        stream: StreamRef { call_id, direction },
    }
}

const fn state(
    granted_seq: u64,
    granted_bytes: u64,
    last_seq: u64,
    cum_bytes: u64,
    closed: bool,
    call_terminal: bool,
) -> StreamState {
    StreamState {
        granted_seq,
        granted_bytes,
        last_seq,
        cum_bytes,
        closed,
        call_terminal,
    }
}

/// A channel that nothing has touched.
const UNTOUCHED: StreamState = state(0, 0, 0, 0, false, false);

async fn read_all<B: Backend>(
    backend: &FaultyBackend<B>,
    stream: &StreamRef,
) -> Result<Vec<StreamItem>, ConformanceError> {
    Ok(backend.read(stream, 1, 1000).await?)
}

/// Asserts that nothing arrives on `events` after what the test did before this point: a marker (a `Waiting` change of
/// the call, which no test here makes) published on the call's channel after it must be the next event, and the events of one channel arrive in the order their
/// publishing calls returned.
async fn assert_no_more_activity<B: Backend>(
    backend: &FaultyBackend<B>,
    call_id: CallId,
    events: &mut EventStream,
    what: &str,
) -> Result<(), ConformanceError> {
    let marker = Event::CallChanged {
        call_id,
        state: CallState::Waiting,
    };
    backend
        .notify(Channel::Call(call_id), marker.clone())
        .await?;
    assert_eq!(next_event(events).await?, marker, "{what}");
    Ok(())
}

async fn cancelled<B: Backend>(
    backend: &FaultyBackend<B>,
    call: &NewCall,
) -> Result<(), ConformanceError> {
    backend
        .cancel(by_id(call.call_id), cancel_request())
        .await?;
    Ok(())
}

pub async fn f50_append_numbers_the_items_of_each_direction_from_1_contiguously<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_channel_call(backend).await?;

    assert_eq!(
        (
            backend.stream_state(&up(&call)).await?,
            backend.stream_state(&down(&call)).await?
        ),
        (UNTOUCHED, UNTOUCHED),
        "a channel nothing touched has no grant, no item and is open, and its call has not ended"
    );
    backend.grant(&up(&call), 3, 100).await?;
    backend.grant(&down(&call), 2, 100).await?;

    for (seq, text) in [(1, "one"), (2, "two"), (3, "three")] {
        assert_eq!(
            backend.append(&up(&call), item(seq, text)).await?,
            AppendResult::Ok,
            "item {seq} follows the last"
        );
    }
    assert_eq!(
        backend.append(&down(&call), item(1, "answer")).await?,
        AppendResult::Ok,
        "the other direction numbers its items from 1 on its own"
    );

    assert_eq!(
        backend.stream_state(&up(&call)).await?,
        state(3, 100, 3, 11, false, false),
        "the channel counts its last seq and the bytes appended"
    );
    assert_eq!(
        backend.stream_state(&down(&call)).await?,
        state(2, 100, 1, 6, false, false),
        "the other direction counts on its own"
    );
    assert_eq!(
        read_all(backend, &up(&call)).await?,
        vec![item(1, "one"), item(2, "two"), item(3, "three")],
        "the items are read in the order they were appended"
    );
    assert_eq!(
        read_all(backend, &down(&call)).await?,
        vec![item(1, "answer")],
        "the other direction holds its own items"
    );
    Ok(())
}

pub async fn f51_an_append_sent_again_is_a_duplicate_that_adds_no_entry_and_no_activity<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_channel_call(backend).await?;
    let mut events = backend.subscribe(&[Channel::Call(call.call_id)]).await?;
    backend.grant(&up(&call), 2, 6).await?;
    backend.append(&up(&call), item(1, "abc")).await?;
    let first = backend.stream_state(&up(&call)).await?;

    assert_eq!(
        backend.append(&up(&call), item(1, "abc")).await?,
        AppendResult::Duplicate,
        "the same seq with the same payload is a duplicate"
    );

    assert_eq!(
        backend.stream_state(&up(&call)).await?,
        first,
        "a duplicate counts nothing again"
    );
    assert_eq!(
        read_all(backend, &up(&call)).await?,
        vec![item(1, "abc")],
        "a duplicate adds no entry"
    );
    backend.append(&up(&call), item(2, "def")).await?;
    assert_eq!(
        backend.append(&up(&call), item(2, "def")).await?,
        AppendResult::Duplicate,
        "an item that filled the bytes granted is still a duplicate, not a refusal for credit"
    );
    assert_eq!(
        backend.append(&up(&call), item(1, "abc")).await?,
        AppendResult::SeqConflict,
        "only the last entry is a duplicate: an older seq is not the next"
    );

    for (what, expected) in [
        ("the grant", activity(call.call_id, StreamDirection::Up)),
        (
            "the first item",
            activity(call.call_id, StreamDirection::Up),
        ),
        (
            "the second item",
            activity(call.call_id, StreamDirection::Up),
        ),
    ] {
        assert_eq!(next_event(&mut events).await?, expected, "{what}");
    }
    assert_no_more_activity(
        backend,
        call.call_id,
        &mut events,
        "a duplicate publishes no activity",
    )
    .await?;
    Ok(())
}

pub async fn f52_a_seq_that_is_neither_the_next_nor_a_duplicate_is_a_conflict_that_writes_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_channel_call(backend).await?;
    let mut events = backend.subscribe(&[Channel::Call(call.call_id)]).await?;

    for refused in [item(2, "skips one"), item(0, "starts at zero"), end(2)] {
        assert_eq!(
            backend.append(&up(&call), refused.clone()).await?,
            AppendResult::SeqConflict,
            "{refused:?} on a channel with no entry is not the first seq, and is no credit's concern"
        );
    }
    backend.grant(&up(&call), 3, 100).await?;
    backend.append(&up(&call), item(1, "one")).await?;
    backend.append(&up(&call), item(2, "two")).await?;
    let before = backend.stream_state(&up(&call)).await?;

    for refused in [
        item(4, "skips one"),
        item(2, "other payload"),
        item(1, "one"),
        item(0, "starts at zero"),
        end(4),
        end(2),
        end(1),
    ] {
        assert_eq!(
            backend.append(&up(&call), refused.clone()).await?,
            AppendResult::SeqConflict,
            "{refused:?} is neither the next seq nor a duplicate of the last entry"
        );
    }
    backend.grant(&down(&call), 0, 0).await?;
    assert_eq!(
        backend
            .append(&down(&call), item(2, "no credit and a gap"))
            .await?,
        AppendResult::SeqConflict,
        "a seq that is wrong is a conflict whatever the credit"
    );

    assert_eq!(
        backend.stream_state(&up(&call)).await?,
        before,
        "a conflict writes nothing"
    );
    assert_eq!(
        read_all(backend, &up(&call)).await?,
        vec![item(1, "one"), item(2, "two")],
        "a conflict adds no entry"
    );
    assert_eq!(
        backend.append(&up(&call), item(3, "three")).await?,
        AppendResult::Ok,
        "the next seq is still the next after every conflict"
    );
    for (what, direction) in [
        ("the grant of up", StreamDirection::Up),
        ("item 1", StreamDirection::Up),
        ("item 2", StreamDirection::Up),
        ("the grant of down", StreamDirection::Down),
        ("item 3", StreamDirection::Up),
    ] {
        assert_eq!(
            next_event(&mut events).await?,
            activity(call.call_id, direction),
            "{what}"
        );
    }
    assert_no_more_activity(
        backend,
        call.call_id,
        &mut events,
        "a conflict publishes no activity",
    )
    .await?;
    Ok(())
}

pub async fn f53_credits_in_items_and_bytes_are_enforced_by_append_and_a_refused_append_writes_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_channel_call(backend).await?;

    assert_eq!(
        backend.append(&up(&call), item(1, "x")).await?,
        AppendResult::NoCredit,
        "a channel with no grant takes no item"
    );
    assert_eq!(
        backend.stream_state(&up(&call)).await?,
        UNTOUCHED,
        "a refused item writes nothing"
    );

    backend.grant(&up(&call), 2, 10).await?;
    backend.append(&up(&call), item(1, "1234")).await?;
    assert_eq!(
        backend.append(&up(&call), item(2, "1234")).await?,
        AppendResult::Ok,
        "an item whose seq is the last one granted is taken"
    );
    assert_eq!(
        backend.append(&up(&call), item(3, "")).await?,
        AppendResult::NoCredit,
        "an item one past the seq granted is refused, though it has no bytes"
    );
    backend.grant(&up(&call), 6, 10).await?;
    assert_eq!(
        backend.append(&up(&call), item(3, "123")).await?,
        AppendResult::NoCredit,
        "an item that takes the bytes appended past the bytes granted is refused: 8 and 3 are 11 of 10"
    );
    assert_eq!(
        backend.stream_state(&up(&call)).await?,
        state(6, 10, 2, 8, false, false),
        "a refusal for bytes counts nothing, so the seq is still the next"
    );
    assert_eq!(
        backend.append(&up(&call), item(3, "12")).await?,
        AppendResult::Ok,
        "an item that brings the bytes appended exactly to the bytes granted is taken"
    );
    assert_eq!(
        backend.append(&up(&call), item(4, "")).await?,
        AppendResult::Ok,
        "an item with no bytes fits where the bytes granted are used up"
    );
    assert_eq!(
        backend.append(&up(&call), item(5, "1")).await?,
        AppendResult::NoCredit,
        "one byte over the bytes granted is refused"
    );
    assert_eq!(
        backend.stream_state(&up(&call)).await?,
        state(6, 10, 4, 10, false, false),
        "the channel holds what was taken and nothing a refusal asked"
    );
    assert_eq!(
        read_all(backend, &up(&call)).await?.len(),
        4,
        "a refused item adds no entry"
    );

    assert_eq!(
        backend.append(&down(&call), item(1, "x")).await?,
        AppendResult::NoCredit,
        "a grant of one direction gives the other none"
    );
    backend.grant(&up(&call), 6, 11).await?;
    assert_eq!(
        backend.append(&up(&call), item(5, "1")).await?,
        AppendResult::Ok,
        "the item a refusal turned away is taken once the grant covers it"
    );
    Ok(())
}

pub async fn f54_a_grant_never_lowers_either_cumulative_value<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_channel_call(backend).await?;

    for (what, granted_seq, granted_bytes, expected) in [
        ("a first grant", 5, 100, (5, 100)),
        ("a grant of fewer items and more bytes", 3, 200, (5, 200)),
        ("a grant of more items and fewer bytes", 9, 50, (9, 200)),
        ("a grant of less of both", 1, 1, (9, 200)),
        ("a grant of nothing", 0, 0, (9, 200)),
        ("a grant of the same", 9, 200, (9, 200)),
    ] {
        backend
            .grant(&up(&call), granted_seq, granted_bytes)
            .await?;
        let reached = backend.stream_state(&up(&call)).await?;
        assert_eq!(
            (reached.granted_seq, reached.granted_bytes),
            expected,
            "{what} raises each value to the larger of the two and lowers none"
        );
    }
    assert_eq!(
        backend.stream_state(&down(&call)).await?,
        UNTOUCHED,
        "a grant of one direction leaves the other as it was"
    );
    Ok(())
}

pub async fn f55_read_returns_the_items_from_a_seq_up_to_max_in_order<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_channel_call(backend).await?;
    assert_eq!(
        backend.read(&up(&call), 1, 10).await?,
        Vec::new(),
        "a channel with no entry reads empty"
    );
    backend.grant(&up(&call), 5, 100).await?;
    for (seq, text) in [(1, "a"), (2, "bb"), (3, "ccc"), (4, "dddd")] {
        backend.append(&up(&call), item(seq, text)).await?;
    }
    backend.append(&up(&call), end(5)).await?;
    let before = backend.stream_state(&up(&call)).await?;

    assert_eq!(
        backend.read(&up(&call), 1, 10).await?,
        vec![
            item(1, "a"),
            item(2, "bb"),
            item(3, "ccc"),
            item(4, "dddd"),
            end(5)
        ],
        "a read from the first seq returns every entry in order, the end marker as such"
    );
    assert_eq!(
        backend.read(&up(&call), 1, 2).await?,
        vec![item(1, "a"), item(2, "bb")],
        "a read returns at most max entries, the first ones"
    );
    assert_eq!(
        backend.read(&up(&call), 3, 2).await?,
        vec![item(3, "ccc"), item(4, "dddd")],
        "a read from a seq starts at it and returns nothing before it"
    );
    assert_eq!(
        backend.read(&up(&call), 5, 10).await?,
        vec![end(5)],
        "a read from the end marker returns it"
    );
    assert_eq!(
        backend.read(&up(&call), 6, 10).await?,
        Vec::new(),
        "a read past the last entry returns nothing"
    );
    assert_eq!(
        backend.read(&down(&call), 1, 10).await?,
        Vec::new(),
        "the other direction holds none of it"
    );
    assert_eq!(
        backend.stream_state(&up(&call)).await?,
        before,
        "reading changes none of what the state tells"
    );
    Ok(())
}

pub async fn f56_an_end_marker_takes_the_next_seq_needs_no_credit_and_closes_its_channel<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_channel_call(backend).await?;

    assert_eq!(
        backend.append(&down(&call), end(1)).await?,
        AppendResult::Ok,
        "an end marker needs no credit, so half-close cannot deadlock"
    );
    assert_eq!(
        backend.stream_state(&down(&call)).await?,
        state(0, 0, 1, 0, true, false),
        "the end marker is numbered like an item, counts no bytes and closes the channel"
    );
    assert_eq!(
        backend.append(&down(&call), item(2, "late")).await?,
        AppendResult::Closed,
        "an item after the end marker is refused as closed"
    );
    assert_eq!(
        backend.append(&down(&call), end(2)).await?,
        AppendResult::Closed,
        "a second end marker with the next seq is refused as closed"
    );
    assert_eq!(
        backend.append(&down(&call), end(1)).await?,
        AppendResult::Duplicate,
        "the end marker sent again is the same entry"
    );
    assert_eq!(
        read_all(backend, &down(&call)).await?,
        vec![end(1)],
        "the channel holds the end marker alone"
    );

    backend.grant(&up(&call), 2, 2).await?;
    backend.append(&up(&call), item(1, "ab")).await?;
    backend.append(&up(&call), item(2, "")).await?;
    assert_eq!(
        backend.append(&up(&call), item(3, "")).await?,
        AppendResult::NoCredit,
        "the grant is used up"
    );
    assert_eq!(
        backend.append(&up(&call), end(4)).await?,
        AppendResult::SeqConflict,
        "the end marker takes the next seq: the one after the last item"
    );
    assert_eq!(
        backend.append(&up(&call), end(2)).await?,
        AppendResult::SeqConflict,
        "an end marker whose seq is an item's is not a duplicate of it"
    );
    assert_eq!(
        backend.append(&up(&call), end(3)).await?,
        AppendResult::Ok,
        "an end marker is taken after every item, with the whole grant used up"
    );
    assert_eq!(
        backend.stream_state(&up(&call)).await?,
        state(2, 2, 3, 2, true, false),
        "the end marker took a seq beyond the grant and no byte"
    );
    assert_eq!(
        read_all(backend, &up(&call)).await?,
        vec![item(1, "ab"), item(2, ""), end(3)],
        "the end marker follows the last item"
    );
    Ok(())
}

/// Ends the attempt of a running call by the loss of its lease, which completes a call that was stopping.
async fn lose_the_attempt<B: Backend>(
    backend: &FaultyBackend<B>,
    running: &super::scenarios::Running,
) -> Result<(), ConformanceError> {
    assert!(matches!(
        backend
            .resolve(of_attempt(
                ResolveReason::AttemptLost,
                &running.attempt(),
                Next::Final
            ))
            .await?,
        Transition::Applied(_)
    ));
    Ok(())
}

/// A channel call a responder has claimed.
async fn running_channel<B: Backend>(
    fixture: &ConformanceFixture<B>,
) -> Result<super::scenarios::Running, ConformanceError> {
    let call = streaming_call(ExchangePattern::Channel, fixture.backend().now().await?);
    run(fixture, call).await
}

pub async fn f57_every_append_that_writes_moves_the_stream_idle_entry_of_its_call<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = running_channel(&fixture).await?;
    let call = running.call.clone();
    let other = running_channel(&fixture).await?.call;
    for stream in [up(&call), down(&call), up(&other)] {
        backend.grant(&stream, 5, 100).await?;
    }
    let start = backend.now().await?;
    let second = |seconds: u64| later(start, Duration::from_secs(seconds));
    let idle_entry = |call: &NewCall| (ExpiryKind::StreamIdle, ExpirySubject::Call(call.call_id));

    backend.append(&up(&call), item(1, "a")).await?;
    backend.append(&up(&other), item(1, "a")).await?;
    fixture.clock().set(second(10))?;
    backend.append(&down(&call), item(1, "b")).await?;
    fixture.clock().set(second(20))?;
    assert_eq!(
        backend.append(&down(&call), item(1, "b")).await?,
        AppendResult::Duplicate
    );
    assert_eq!(
        backend.append(&down(&call), item(3, "gap")).await?,
        AppendResult::SeqConflict
    );
    backend.grant(&down(&call), 6, 100).await?;

    fixture.clock().set(earlier(second(30), ONE_MICROSECOND))?;
    assert_eq!(
        claim_idle(backend).await?.1,
        Vec::new(),
        "no entry is due before an idle timeout has passed since an item"
    );
    fixture.clock().set(second(30))?;
    let (claim_id, due) = claim_idle(backend).await?;
    assert_eq!(
        due.iter()
            .map(|entry| (entry.kind(), entry.subject().clone()))
            .collect::<Vec<_>>(),
        vec![idle_entry(&other)],
        "an idle timeout after its item the entry of a call is due; an item of the other direction moved the \
         entry of the other call, and neither a duplicate, a conflict nor a grant moved it"
    );
    let ids: Vec<_> = due.iter().map(|entry| entry.id().clone()).collect();
    backend
        .ack_expired(ExpiryKind::StreamIdle, &claim_id, &ids)
        .await?;

    fixture.clock().set(earlier(second(40), ONE_MICROSECOND))?;
    assert_eq!(
        claim_idle(backend).await?.1,
        Vec::new(),
        "the entry moved by an item of down at ten seconds is not due before forty"
    );
    fixture.clock().set(second(40))?;
    assert_eq!(
        claim_idle(backend)
            .await?
            .1
            .iter()
            .map(|entry| (entry.kind(), entry.subject().clone()))
            .collect::<Vec<_>>(),
        vec![idle_entry(&call)],
        "it is due an idle timeout after that item"
    );

    fixture.clock().set(second(50))?;
    assert_eq!(backend.append(&up(&call), end(2)).await?, AppendResult::Ok);
    fixture.clock().set(second(70))?;
    assert_eq!(
        claim_idle(backend).await?.1,
        Vec::new(),
        "the end marker moved the entry like an item: the claim's own hold ended at seventy, the entry is due at eighty"
    );
    fixture.clock().set(second(80))?;
    assert_eq!(
        claim_idle(backend)
            .await?
            .1
            .iter()
            .map(|entry| (entry.kind(), entry.subject().clone()))
            .collect::<Vec<_>>(),
        vec![idle_entry(&call)],
        "it is due an idle timeout after the end marker"
    );

    cancelled(backend, &call).await?;
    fixture.clock().set(second(300))?;
    lose_the_attempt(backend, &running).await?;
    assert_eq!(
        claim_idle(backend).await?.1,
        Vec::new(),
        "a call that ended has no idle entry left, whatever claim held it"
    );
    Ok(())
}

/// Claims the due `StreamIdle` entries under a new claim.
async fn claim_idle<B: Backend>(
    backend: &FaultyBackend<B>,
) -> Result<(ClaimId, Vec<crate::types::Expired>), ConformanceError> {
    let claim_id = ClaimId::generate();
    let due = backend
        .claim_expired(claim_id.clone(), ExpiryKind::StreamIdle, 10, CLAIM_TTL)
        .await?;
    Ok((claim_id, due))
}

pub async fn f58_an_append_to_a_call_that_ended_is_closed_and_what_was_appended_stays_readable<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_channel_call(backend).await?;
    backend.grant(&up(&call), 3, 100).await?;
    backend.append(&up(&call), item(1, "kept")).await?;
    cancelled(backend, &call).await?;
    let mut events = backend.subscribe(&[Channel::Call(call.call_id)]).await?;

    for refused in [item(2, "late"), end(2), item(1, "kept")] {
        assert_eq!(
            backend.append(&up(&call), refused.clone()).await?,
            AppendResult::Closed,
            "{refused:?} is refused: the call ended"
        );
    }
    assert_eq!(
        backend.append(&down(&call), end(1)).await?,
        AppendResult::Closed,
        "an end marker needs no credit and is refused all the same: the call ended"
    );
    backend.grant(&up(&call), 9, 900).await?;

    assert_eq!(
        backend.stream_state(&up(&call)).await?,
        state(3, 100, 1, 4, false, true),
        "the state says the call ended, keeps what it was, and a grant of an ended call changes nothing"
    );
    assert_eq!(
        read_all(backend, &up(&call)).await?,
        vec![item(1, "kept")],
        "what was appended before the call ended is readable until the channel is swept"
    );
    assert_no_more_activity(
        backend,
        call.call_id,
        &mut events,
        "an ended call's refused appends and its grant publish no activity",
    )
    .await?;
    Ok(())
}

pub async fn f82_a_grant_is_published_and_stream_state_reflects_it_at_once<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_channel_call(backend).await?;
    let other = admitted_channel_call(backend).await?;
    let mut events = backend.subscribe(&[Channel::Call(call.call_id)]).await?;
    let mut other_events = backend.subscribe(&[Channel::Call(other.call_id)]).await?;

    for (stream, granted_seq, granted_bytes, expected) in [
        (up(&call), 2, 20, state(2, 20, 0, 0, false, false)),
        (down(&call), 1, 10, state(1, 10, 0, 0, false, false)),
        (up(&call), 1, 5, state(2, 20, 0, 0, false, false)),
    ] {
        backend.grant(&stream, granted_seq, granted_bytes).await?;
        assert_eq!(
            backend.stream_state(&stream).await?,
            expected,
            "the state shows the grant as soon as it returned"
        );
        assert_eq!(
            next_event(&mut events).await?,
            activity(call.call_id, stream.direction),
            "every grant publishes the activity of its direction, one that lowers nothing as well"
        );
    }
    assert_no_more_activity(
        backend,
        call.call_id,
        &mut events,
        "each grant published once",
    )
    .await?;
    assert_no_more_activity(
        backend,
        other.call_id,
        &mut other_events,
        "a grant publishes on the channel of its own call alone",
    )
    .await?;
    Ok(())
}

pub async fn f334_the_stream_methods_refuse_a_call_they_cannot_serve_and_a_read_of_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let plain = new_call(&chat(), backend.now().await?);
    backend.admit(plain.clone()).await?;
    let request_stream = streaming_call(ExchangePattern::RequestStream, backend.now().await?);
    backend.admit(request_stream.clone()).await?;
    let stream_request = streaming_call(ExchangePattern::StreamRequest, backend.now().await?);
    backend.admit(stream_request.clone()).await?;
    let channel = admitted_channel_call(backend).await?;
    let unknown = streaming_call(ExchangePattern::Channel, backend.now().await?);

    let refusals = [
        ("an unknown call", up(&unknown)),
        ("a request-response call", up(&plain)),
        ("a request-response call", down(&plain)),
        (
            "the up channel of a request-stream call",
            up(&request_stream),
        ),
        (
            "the down channel of a stream-request call",
            down(&stream_request),
        ),
    ];
    for (what, stream) in &refusals {
        let results = [
            ("grant", backend.grant(stream, 1, 1).await.err()),
            ("stream_state", backend.stream_state(stream).await.err()),
            ("append", backend.append(stream, item(1, "x")).await.err()),
            (
                "append of the end",
                backend.append(stream, end(1)).await.err(),
            ),
            ("read", backend.read(stream, 1, 1).await.err()),
        ];
        for (method, error) in results {
            assert!(
                matches!(error, Some(BackendError::Invalid { .. })),
                "{method} of {what} is invalid: {error:?}"
            );
        }
    }
    assert!(
        matches!(
            backend.read(&up(&channel), 0, 1).await,
            Err(BackendError::Invalid { .. })
        ),
        "a read from seq 0 is invalid: seqs start at 1"
    );
    assert!(
        matches!(
            backend.read(&up(&channel), 1, 0).await,
            Err(BackendError::Invalid { .. })
        ),
        "a read of no items is invalid"
    );
    for stream in [down(&request_stream), up(&stream_request)] {
        backend.grant(&stream, 1, 1).await?;
        assert_eq!(
            backend.append(&stream, item(1, "x")).await?,
            AppendResult::Ok,
            "the channel a pattern has is served"
        );
    }
    Ok(())
}

pub async fn f62_sweep_of_streams_removes_only_the_channels_of_calls_that_ended_a_minute_ago<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = admitted_channel_call(backend).await?;
    let ended = admitted_channel_call(backend).await?;
    let ended_later = admitted_channel_call(backend).await?;
    for call in [&running, &ended, &ended_later] {
        backend.grant(&up(call), 2, 10).await?;
        backend.append(&up(call), item(1, "kept")).await?;
    }
    cancelled(backend, &ended).await?;
    let ended_at = backend.now().await?;
    fixture.clock().advance(Duration::from_secs(30))?;
    cancelled(backend, &ended_later).await?;

    fixture
        .clock()
        .set(earlier(later(ended_at, STREAM_RETENTION), ONE_MICROSECOND))?;
    assert_eq!(
        backend.sweep(SweepKind::Streams, 10).await?,
        0,
        "the channels of a call are kept for a minute after it ended"
    );
    fixture.clock().set(later(ended_at, STREAM_RETENTION))?;
    assert_eq!(
        backend.sweep(SweepKind::Streams, 10).await?,
        1,
        "a minute after it ended, the channel of the call is deleted and the call that ended later is kept"
    );
    assert_eq!(
        backend.sweep(SweepKind::Streams, 10).await?,
        0,
        "sweeping again deletes nothing more"
    );
    assert_eq!(
        (
            backend.read(&up(&ended), 1, 10).await?,
            backend.stream_state(&up(&ended)).await?
        ),
        (Vec::new(), state(0, 0, 0, 0, false, true)),
        "a swept channel reads as one nothing touched, of a call that ended"
    );
    assert_eq!(
        read_all(backend, &up(&ended_later)).await?,
        vec![item(1, "kept")],
        "the channel of the call that ended later is kept"
    );
    assert_eq!(
        read_all(backend, &up(&running)).await?,
        vec![item(1, "kept")],
        "the channel of a call that runs is never swept, though its call is old"
    );
    fixture.clock().advance(Duration::from_secs(30))?;
    assert_eq!(
        backend.sweep(SweepKind::Streams, 10).await?,
        1,
        "the channel of the call that ended later is deleted when its own minute is over"
    );
    assert!(
        matches!(
            backend.sweep(SweepKind::Streams, 0).await,
            Err(BackendError::Invalid { .. })
        ),
        "a sweep of no records is invalid"
    );
    Ok(())
}

pub async fn f64_stream_activity_is_published_for_each_direction_on_the_channel_of_its_call<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_channel_call(backend).await?;
    let other = admitted_channel_call(backend).await?;
    let mut events = backend.subscribe(&[Channel::Call(call.call_id)]).await?;
    let mut other_events = backend.subscribe(&[Channel::Call(other.call_id)]).await?;

    backend.grant(&down(&call), 1, 10).await?;
    backend.append(&down(&call), item(1, "x")).await?;
    backend.append(&down(&call), end(2)).await?;
    backend.append(&up(&call), end(1)).await?;

    for (what, direction) in [
        ("the grant of down", StreamDirection::Down),
        ("an item of down", StreamDirection::Down),
        ("the end marker of down", StreamDirection::Down),
        ("the end marker of up", StreamDirection::Up),
    ] {
        assert_eq!(
            next_event(&mut events).await?,
            activity(call.call_id, direction),
            "{what} publishes the activity of its direction"
        );
    }
    assert_no_more_activity(backend, call.call_id, &mut events, "nothing more was done").await?;
    assert_no_more_activity(
        backend,
        other.call_id,
        &mut other_events,
        "the activity of a call is published on its own channel alone",
    )
    .await?;
    Ok(())
}

/// A new call of a streaming op whose caller's stream is held by `caller_node`.
fn streaming_call_from(
    caller_node: NodeId,
    admitted_at: ostrel_gateway_proto::identifiers::Ts,
) -> NewCall {
    let mut call = streaming_call(ExchangePattern::Channel, admitted_at);
    call.record.caller_node = caller_node.to_string();
    call
}

/// The nodes of the calls of F94.
#[derive(Clone, Copy)]
struct Homes {
    caller: NodeId,
    first: NodeId,
    second: NodeId,
}

async fn a_re_homed_attempt_names_its_new_node_alone_and_an_end_empties_every_node<B: Backend>(
    backend: &FaultyBackend<B>,
    homes: &Homes,
    streaming: &NewCall,
    second_streaming: &NewCall,
) -> Result<(), ConformanceError> {
    let Homes {
        caller,
        first: first_home,
        second: second_home,
    } = *homes;
    let sorted = |mut calls: Vec<CallId>| {
        calls.sort();
        calls
    };
    let attempt = super::samples::unicast_attempt(streaming.call_id, 1);
    backend
        .progress(&[heartbeat(&attempt, "responder-session", second_home)])
        .await?;
    assert_eq!(
        (
            streams_of(backend, &first_home).await?,
            streams_of(backend, &second_home).await?
        ),
        (Vec::new(), vec![streaming.call_id]),
        "a re-homed attempt names its new node alone"
    );

    backend
        .progress(&[heartbeat(&attempt, "responder-session", caller)])
        .await?;
    assert_eq!(
        (
            streams_of(backend, &second_home).await?,
            streams_of(backend, &caller).await?
        ),
        (
            Vec::new(),
            sorted(vec![streaming.call_id, second_streaming.call_id])
        ),
        "an attempt re-homed to the caller's node adds the call there once"
    );

    backend
        .progress(&[heartbeat(&attempt, "responder-session", second_home)])
        .await?;
    backend
        .cancel(by_id(second_streaming.call_id), cancel_request())
        .await?;
    assert_eq!(
        (
            streams_of(backend, &caller).await?,
            streams_of(backend, &second_home).await?
        ),
        (vec![streaming.call_id], vec![streaming.call_id]),
        "a call that ended through a cancel leaves the node, and one still running stays"
    );

    backend
        .complete(&attempt, ok_result("done"), Next::Final)
        .await?;
    assert_eq!(
        (
            streams_of(backend, &caller).await?,
            streams_of(backend, &second_home).await?,
            streams_of(backend, &first_home).await?
        ),
        (Vec::new(), Vec::new(), Vec::new()),
        "a call that completed leaves every node in the step that ended it"
    );
    Ok(())
}

async fn streams_of<B: Backend>(
    backend: &FaultyBackend<B>,
    node_id: &NodeId,
) -> Result<Vec<CallId>, ConformanceError> {
    Ok(backend.streaming_calls_of(node_id).await?)
}

pub async fn f94_the_streaming_calls_of_a_node_are_those_whose_caller_or_attempt_it_holds_until_they_end<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let caller = NodeId::generate();
    let first_home = NodeId::generate();
    let second_home = NodeId::generate();
    let now = backend.now().await?;
    let streaming = streaming_call_from(caller, now);
    let second_streaming = streaming_call_from(caller, now);
    let mut plain = new_call(&chat(), now);
    plain.record.caller_node = caller.to_string();
    let mut nodeless = streaming_call(ExchangePattern::Channel, now);
    nodeless.record.caller_node = String::new();
    let sorted = |mut calls: Vec<CallId>| {
        calls.sort();
        calls
    };

    assert_eq!(
        streams_of(backend, &caller).await?,
        Vec::new(),
        "a node nothing names holds no stream"
    );
    for call in [&streaming, &second_streaming, &plain, &nodeless] {
        backend.admit(call.clone()).await?;
    }
    assert_eq!(
        streams_of(backend, &caller).await?,
        sorted(vec![streaming.call_id, second_streaming.call_id]),
        "admit adds the caller's node for streaming calls, by call id, and for no other call"
    );

    let responder = registration(
        &session("responder-session"),
        first_home,
        &group(GROUP),
        &[chat()],
    );
    backend.register(responder.clone()).await?;
    backend
        .dispatch(
            &streaming.call_id,
            dispatch_to(&group(GROUP), streaming.deadline),
        )
        .await?;
    let claimed = backend
        .claim_invocations(claim_request(&responder, "claim-of-stream", 1))
        .await?;
    assert_eq!(
        claimed.invocations.len(),
        1,
        "the responder claims the call"
    );
    assert_eq!(
        streams_of(backend, &first_home).await?,
        vec![streaming.call_id],
        "a claim adds the node of the attempt"
    );
    assert_eq!(
        streams_of(backend, &caller).await?,
        sorted(vec![streaming.call_id, second_streaming.call_id]),
        "and leaves the caller's node as it was"
    );

    let homes = Homes {
        caller,
        first: first_home,
        second: second_home,
    };
    a_re_homed_attempt_names_its_new_node_alone_and_an_end_empties_every_node(
        backend,
        &homes,
        &streaming,
        &second_streaming,
    )
    .await?;
    Ok(())
}

const IDLE_REASON: &str = "IDLE_TIMEOUT";
const INTERRUPTED_REASON: &str = "STREAM_INTERRUPTED";
const VIOLATION_REASON: &str = "REJECTED";

/// What the core decides for a caller's item over the limit of its op.
fn too_large() -> Outcome {
    Outcome {
        code: OutcomeCode::Rejected.into(),
        reject_reason: RejectReason::PayloadTooLarge.into(),
        detail: "an item is larger than the op allows".to_owned(),
        detail_code: "MAX_ITEMS".to_owned(),
        ..Outcome::default()
    }
}

fn violated(call_id: CallId, outcome: Outcome) -> Resolve {
    stream_end(ResolveReason::StreamViolated { outcome }, call_id)
}

fn stream_end(reason: ResolveReason, call_id: CallId) -> Resolve {
    of_call(reason, call_id, Next::Final)
}

/// A call of a streaming op whose responder has claimed it, one item taken at the time the call started.
async fn running_stream<B: Backend>(
    fixture: &ConformanceFixture<B>,
) -> Result<super::scenarios::Running, ConformanceError> {
    let call = streaming_call(ExchangePattern::Channel, fixture.backend().now().await?);
    let running = run(fixture, call).await?;
    let backend = fixture.backend();
    backend.grant(&up(&running.call), 2, 100).await?;
    backend.append(&up(&running.call), item(1, "a")).await?;
    Ok(running)
}

pub async fn f335_a_stream_idle_resolve_stops_the_attempt_of_a_running_call_with_idle_timeout_pending<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = running_stream(&fixture).await?;
    let attempt = running.attempt();
    let before = record_of(backend, &running.call_id()).await?;
    let mut node_events = backend
        .subscribe(&[Channel::Node(running.responder.node_id)])
        .await?;
    let mut call_events = backend
        .subscribe(&[Channel::Call(running.call_id())])
        .await?;
    let idle_at = later(backend.now().await?, IDLE_TIMEOUT);
    fixture.clock().set(idle_at)?;
    let (_claim, due) = claim_idle(backend).await?;
    assert_eq!(
        subjects(&due),
        vec![(
            ExpiryKind::StreamIdle,
            ExpirySubject::Call(running.call_id())
        )],
        "the idle entry of the call is due"
    );

    assert!(
        matches!(
            backend
                .resolve(stream_end(ResolveReason::StreamIdle, running.call_id()))
                .await?,
            Transition::Applied(_)
        ),
        "the call took no item for an idle timeout"
    );

    let pending = with_detail_code(
        call_outcome(
            running.call_id(),
            OutcomeCode::DeadlineExceeded,
            Executed::Unknown,
            1,
        ),
        IDLE_REASON,
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        stopping_record(&before, &pending, IDLE_REASON, idle_at),
        "the call keeps running with DEADLINE_EXCEEDED, IDLE_TIMEOUT pending while its attempt stops"
    );
    assert_eq!(
        next_event(&mut node_events).await?,
        Event::CancelAttempt {
            attempt: attempt.clone(),
            reason: IDLE_REASON.to_owned(),
        },
        "the responder's node is told to cancel the attempt"
    );
    assert_eq!(
        next_event(&mut call_events).await?,
        Event::CallChanged {
            call_id: running.call_id(),
            state: CallState::Running,
        },
        "the pending outcome is published on the call's channel"
    );
    assert_eq!(
        backend
            .resolve(stream_end(ResolveReason::StreamIdle, running.call_id()))
            .await?,
        Transition::Stale,
        "a call that is ending is not ended again"
    );
    fixture.clock().advance(CLAIM_TTL)?;
    assert_eq!(
        claim_idle(backend).await?.1,
        Vec::new(),
        "the idle entry went with the resolve, whatever claim held it"
    );
    assert!(matches!(
        backend
            .resolve(of_attempt(
                ResolveReason::AttemptLost,
                &attempt,
                Next::Final
            ))
            .await?,
        Transition::Applied(_)
    ));
    await_event(
        &mut call_events,
        &Event::CallChanged {
            call_id: running.call_id(),
            state: CallState::Completed,
        },
    )
    .await?;
    assert_eq!(
        record_of(backend, &running.call_id()).await?.outcome,
        Some(pending),
        "when the attempt ends, the pending outcome becomes final"
    );
    Ok(())
}

pub async fn f336_a_stream_idle_resolve_is_stale_unless_the_idle_entry_is_the_one_that_came_due<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = running_stream(&fixture).await?;
    let start = backend.now().await?;
    let before = record_of(backend, &running.call_id()).await?;

    fixture
        .clock()
        .set(earlier(later(start, IDLE_TIMEOUT), ONE_MICROSECOND))?;
    assert_eq!(
        backend
            .resolve(stream_end(ResolveReason::StreamIdle, running.call_id()))
            .await?,
        Transition::Stale,
        "one microsecond before the idle timeout the call is not idle"
    );

    fixture.clock().set(later(start, IDLE_TIMEOUT))?;
    let (claim_id, due) = claim_idle(backend).await?;
    assert_eq!(due.len(), 1, "a reaper claims the entry that came due");
    assert_eq!(
        backend.append(&up(&running.call), item(2, "b")).await?,
        AppendResult::Ok,
        "an item arrives after the claim"
    );
    assert_eq!(
        backend
            .resolve(stream_end(ResolveReason::StreamIdle, running.call_id()))
            .await?,
        Transition::Stale,
        "the entry the reaper claimed was moved by the item, so the stream that took it is not ended as idle"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        before,
        "a stale resolve changes nothing"
    );
    let ids: Vec<_> = due.iter().map(|entry| entry.id().clone()).collect();
    backend
        .ack_expired(ExpiryKind::StreamIdle, &claim_id, &ids)
        .await?;
    fixture.clock().advance(IDLE_TIMEOUT)?;
    assert_eq!(
        subjects(&claim_idle(backend).await?.1),
        vec![(
            ExpiryKind::StreamIdle,
            ExpirySubject::Call(running.call_id())
        )],
        "the acknowledgement of the old claim left the entry the item moved"
    );
    assert!(matches!(
        backend
            .resolve(stream_end(ResolveReason::StreamIdle, running.call_id()))
            .await?,
        Transition::Applied(_)
    ));
    Ok(())
}

pub async fn f337_a_stream_idle_resolve_leaves_a_call_nobody_claimed_alone<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_channel_call(backend).await?;
    backend.grant(&up(&call), 1, 10).await?;
    backend.append(&up(&call), item(1, "a")).await?;
    let before = record_of(backend, &call.call_id).await?;
    fixture
        .clock()
        .set(later(backend.now().await?, IDLE_TIMEOUT))?;
    claim_idle(backend).await?;

    assert_eq!(
        backend
            .resolve(stream_end(ResolveReason::StreamIdle, call.call_id))
            .await?,
        Transition::Stale,
        "a call no responder claimed is not idle, whatever it took while it waited"
    );

    assert_eq!(
        record_of(backend, &call.call_id).await?,
        before,
        "nothing of the call changed"
    );
    assert_eq!(
        backend.append(&up(&call), item(2, "b")).await?,
        AppendResult::NoCredit,
        "the call goes on taking what it was granted"
    );
    Ok(())
}

pub async fn f338_a_stream_interrupted_resolve_stops_the_attempt_of_a_running_call_and_is_applied_once<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = running_stream(&fixture).await?;
    let attempt = running.attempt();
    let before = record_of(backend, &running.call_id()).await?;
    let at = backend.now().await?;
    let mut node_events = backend
        .subscribe(&[Channel::Node(running.responder.node_id)])
        .await?;

    assert!(
        matches!(
            backend
                .resolve(stream_end(
                    ResolveReason::StreamInterrupted { detail_code: None },
                    running.call_id()
                ))
                .await?,
            Transition::Applied(_)
        ),
        "a stream whose node died is interrupted, whether or not it has been idle"
    );

    let pending = call_outcome(
        running.call_id(),
        OutcomeCode::StreamInterrupted,
        Executed::Unknown,
        1,
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        stopping_record(&before, &pending, INTERRUPTED_REASON, at),
        "STREAM_INTERRUPTED is pending while the attempt stops"
    );
    assert_eq!(
        next_event(&mut node_events).await?,
        Event::CancelAttempt {
            attempt: attempt.clone(),
            reason: INTERRUPTED_REASON.to_owned(),
        },
        "the responder's node is told to cancel the attempt"
    );
    assert_eq!(
        backend
            .resolve(stream_end(
                ResolveReason::StreamInterrupted { detail_code: None },
                running.call_id()
            ))
            .await?,
        Transition::Stale,
        "a call that is ending is not interrupted again"
    );
    assert_eq!(
        backend
            .streaming_calls_of(&running.responder.node_id)
            .await?,
        vec![running.call_id()],
        "the call is held by its nodes until it ends"
    );
    fixture.clock().advance(ATTEMPT_LEASE_TTL)?;
    assert!(matches!(
        backend
            .resolve(of_attempt(
                ResolveReason::AttemptLost,
                &attempt,
                Next::Final
            ))
            .await?,
        Transition::Applied(_)
    ));
    assert_eq!(
        record_of(backend, &running.call_id()).await?.outcome,
        Some(pending),
        "when the attempt ends, the pending outcome becomes final"
    );
    assert_eq!(
        backend
            .streaming_calls_of(&running.responder.node_id)
            .await?,
        Vec::new(),
        "and the call has left its nodes"
    );
    assert_eq!(
        backend
            .resolve(stream_end(
                ResolveReason::StreamInterrupted { detail_code: None },
                running.call_id()
            ))
            .await?,
        Transition::Stale,
        "a call that ended is not interrupted"
    );
    Ok(())
}

pub async fn f416_a_stream_interrupted_resolve_with_a_detail_code_ends_the_call_with_it_and_an_empty_one_is_invalid<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = running_stream(&fixture).await?;
    let unclaimed = admitted_channel_call(backend).await?;
    let gap = || ResolveReason::StreamInterrupted {
        detail_code: Some("SEQ_GAP".to_owned()),
    };

    assert!(
        matches!(
            backend
                .resolve(stream_end(
                    ResolveReason::StreamInterrupted {
                        detail_code: Some(String::new())
                    },
                    unclaimed.call_id
                ))
                .await,
            Err(BackendError::Invalid { .. })
        ),
        "a detail code that is empty names nothing"
    );
    assert_eq!(
        record_of(backend, &unclaimed.call_id).await?.state,
        CallState::Admitted,
        "and the refusal ended nothing"
    );

    assert!(matches!(
        backend
            .resolve(stream_end(gap(), unclaimed.call_id))
            .await?,
        Transition::Applied(_)
    ));
    assert_eq!(
        record_of(backend, &unclaimed.call_id)
            .await?
            .outcome
            .map(|outcome| (outcome.code(), outcome.detail_code)),
        Some((OutcomeCode::StreamInterrupted, "SEQ_GAP".to_owned())),
        "a call nobody claimed ends with the detail code"
    );

    assert!(matches!(
        backend
            .resolve(stream_end(gap(), running.call_id()))
            .await?,
        Transition::Applied(_)
    ));
    let pending = record_of(backend, &running.call_id()).await?;
    assert_eq!(
        pending
            .branches
            .first()
            .and_then(|branch| branch.pending_outcome.as_ref())
            .map(|outcome| (outcome.code(), outcome.detail_code.clone())),
        Some((OutcomeCode::StreamInterrupted, "SEQ_GAP".to_owned())),
        "a running call keeps the outcome with its detail code pending while its attempt stops"
    );
    Ok(())
}

pub async fn f339_a_stream_interrupted_resolve_completes_a_call_nobody_claimed_and_is_stale_for_a_call_that_is_not_there<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_channel_call(backend).await?;

    assert!(matches!(
        backend
            .resolve(stream_end(
                ResolveReason::StreamInterrupted { detail_code: None },
                call.call_id
            ))
            .await?,
        Transition::Applied(_)
    ));

    let record = record_of(backend, &call.call_id).await?;
    assert_eq!(
        (
            record.state,
            record.outcome.map(|outcome| (
                outcome.code(),
                outcome.detail_code.clone(),
                outcome.executed()
            ))
        ),
        (
            CallState::Completed,
            Some((OutcomeCode::StreamInterrupted, String::new(), Executed::No))
        ),
        "a call that has no attempt ends at once"
    );
    for reason in [
        ResolveReason::StreamInterrupted { detail_code: None },
        ResolveReason::StreamIdle,
    ] {
        assert_eq!(
            backend
                .resolve(stream_end(reason.clone(), call.call_id))
                .await?,
            Transition::Stale,
            "{reason:?} of a call that ended"
        );
        assert_eq!(
            backend
                .resolve(stream_end(reason.clone(), CallId::generate()))
                .await?,
            Transition::Stale,
            "{reason:?} of a call nobody admitted"
        );
    }
    Ok(())
}

pub async fn f340_the_stream_resolves_refuse_a_target_a_continuation_and_a_call_they_do_not_end<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = running_stream(&fixture).await?;
    let plain = new_call(&chat(), backend.now().await?);
    backend.admit(plain.clone()).await?;
    let before = record_of(backend, &running.call_id()).await?;

    for reason in [
        ResolveReason::StreamInterrupted { detail_code: None },
        ResolveReason::StreamIdle,
    ] {
        for (what, resolve) in [
            (
                "an attempt",
                of_attempt(reason.clone(), &running.attempt(), Next::Final),
            ),
            (
                "a continuation that is not final",
                of_call(
                    reason.clone(),
                    running.call_id(),
                    Next::RetryAt(later(before.admitted_at, IDLE_TIMEOUT)),
                ),
            ),
            (
                "a call that is not a streaming call",
                stream_end(reason.clone(), plain.call_id),
            ),
            (
                "an unclaimed attempt",
                Resolve {
                    reason: reason.clone(),
                    target: ResolveTarget::Unclaimed {
                        call_id: running.call_id(),
                        attempt: ostrel_gateway_proto::identifiers::AttemptNumber::FIRST,
                    },
                    next: Next::Final,
                },
            ),
        ] {
            let refused = backend.resolve(resolve).await;
            assert!(
                matches!(refused, Err(BackendError::Invalid { .. })),
                "{reason:?} of {what} is invalid: {refused:?}"
            );
        }
    }
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        before,
        "a refusal writes nothing"
    );
    assert_eq!(
        record_of(backend, &plain.call_id).await?.state,
        CallState::Admitted
    );
    Ok(())
}

pub async fn f9_a_node_whose_lease_ended_has_its_streaming_calls_interrupted_through_the_set_and_the_resolve<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let caller = node("1.0.0");
    let other = node("1.0.0");
    backend.node_heartbeat(&caller, NODE_TTL).await?;
    backend.node_heartbeat(&other, NODE_TTL).await?;
    let mut held = streaming_call(ExchangePattern::Channel, backend.now().await?);
    held.record.caller_node = caller.node_id.to_string();
    backend.admit(held.clone()).await?;
    let mut elsewhere = streaming_call(ExchangePattern::Channel, backend.now().await?);
    elsewhere.record.caller_node = other.node_id.to_string();
    backend.admit(elsewhere.clone()).await?;
    backend.grant(&up(&held), 2, 10).await?;
    backend.append(&up(&held), item(1, "before")).await?;

    fixture.clock().advance(NODE_TTL)?;
    backend.node_heartbeat(&other, NODE_TTL).await?;
    let due = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::NodeLease, 10, CLAIM_TTL)
        .await?;
    assert_eq!(
        subjects(&due),
        vec![(ExpiryKind::NodeLease, ExpirySubject::Node(caller.node_id))],
        "the lease of the node that holds the caller's stream is due"
    );

    let streams = streams_of(backend, &caller.node_id).await?;
    assert_eq!(streams, vec![held.call_id], "the node holds one stream");
    for call_id in streams {
        assert!(matches!(
            backend
                .resolve(stream_end(
                    ResolveReason::StreamInterrupted { detail_code: None },
                    call_id
                ))
                .await?,
            Transition::Applied(_)
        ));
    }

    let record = record_of(backend, &held.call_id).await?;
    assert_eq!(
        (record.state, record.outcome.map(|outcome| outcome.code())),
        (CallState::Completed, Some(OutcomeCode::StreamInterrupted)),
        "the stream of the dead node ended STREAM_INTERRUPTED"
    );
    assert_eq!(
        (
            streams_of(backend, &caller.node_id).await?,
            streams_of(backend, &other.node_id).await?
        ),
        (Vec::new(), vec![elsewhere.call_id]),
        "the set of the dead node is empty and the stream of the live node is untouched"
    );
    assert_eq!(
        backend.append(&up(&elsewhere), item(1, "x")).await?,
        AppendResult::NoCredit,
        "the other call still runs"
    );
    assert_eq!(
        backend.append(&up(&held), item(2, "after")).await?,
        AppendResult::Closed,
        "the interrupted stream takes nothing more"
    );
    Ok(())
}

pub async fn f341_a_claimed_streaming_call_that_takes_no_item_has_its_stream_idle_entry_due_an_idle_timeout_after_the_claim<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut without_timeout = streaming_call(ExchangePattern::Channel, backend.now().await?);
    without_timeout
        .record
        .policy
        .as_mut()
        .and_then(|policy| policy.stream.as_mut())
        .map(|stream| stream.idle_timeout_ms = 0)
        .ok_or(ConformanceError::Setup {
            what: "a streaming sample call has a stream policy",
        })?;
    let plain = new_call(&chat(), backend.now().await?);
    let streaming = streaming_call(ExchangePattern::RequestStream, backend.now().await?);
    let streaming = run(&fixture, streaming).await?;
    let claimed_at = backend.now().await?;
    run(&fixture, without_timeout).await?;
    run(&fixture, plain).await?;

    fixture
        .clock()
        .set(earlier(later(claimed_at, IDLE_TIMEOUT), ONE_MICROSECOND))?;
    assert_eq!(
        claim_idle(backend).await?.1,
        Vec::new(),
        "one microsecond before the idle timeout nothing is idle"
    );
    fixture.clock().set(later(claimed_at, IDLE_TIMEOUT))?;
    let (_claim, due) = claim_idle(backend).await?;
    assert_eq!(
        subjects(&due),
        vec![(
            ExpiryKind::StreamIdle,
            ExpirySubject::Call(streaming.call_id())
        )],
        "the claim armed the idle entry of the streaming call that took no item, and of no other call: the \
         streaming call whose policy has no idle timeout and the request-response call have none"
    );
    assert!(
        matches!(
            backend
                .resolve(stream_end(ResolveReason::StreamIdle, streaming.call_id()))
                .await?,
            Transition::Applied(_)
        ),
        "a stream with no traffic ends at its idle timeout"
    );
    Ok(())
}

pub async fn f342_a_stream_violated_resolve_stops_the_attempt_of_a_running_call_with_the_outcome_the_core_decided_pending<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = running_stream(&fixture).await?;
    let attempt = running.attempt();
    let before = record_of(backend, &running.call_id()).await?;
    let at = backend.now().await?;
    let mut node_events = backend
        .subscribe(&[Channel::Node(running.responder.node_id)])
        .await?;

    assert!(matches!(
        backend
            .resolve(violated(running.call_id(), too_large()))
            .await?,
        Transition::Applied(_)
    ));

    let pending = Outcome {
        executed: Executed::Unknown.into(),
        attempts: 1,
        call_id: running.call_id().to_string(),
        ..too_large()
    };
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        stopping_record(&before, &pending, VIOLATION_REASON, at),
        "the outcome of the core, with its reject reason and codes, is pending while the attempt stops"
    );
    assert_eq!(
        next_event(&mut node_events).await?,
        Event::CancelAttempt {
            attempt: attempt.clone(),
            reason: VIOLATION_REASON.to_owned(),
        },
        "the responder's node is told to cancel for the name of the code"
    );
    assert_eq!(
        backend
            .resolve(violated(running.call_id(), too_large()))
            .await?,
        Transition::Stale,
        "a call that is ending is not ended again"
    );
    assert_eq!(
        backend
            .resolve(stream_end(
                ResolveReason::StreamInterrupted { detail_code: None },
                running.call_id()
            ))
            .await?,
        Transition::Stale,
        "and the first outcome decided wins"
    );
    fixture.clock().advance(ATTEMPT_LEASE_TTL)?;
    assert!(matches!(
        backend
            .resolve(of_attempt(
                ResolveReason::AttemptLost,
                &attempt,
                Next::Final
            ))
            .await?,
        Transition::Applied(_)
    ));
    assert_eq!(
        record_of(backend, &running.call_id()).await?.outcome,
        Some(pending),
        "when the attempt ends, the pending outcome becomes final"
    );
    assert_eq!(
        backend
            .streaming_calls_of(&running.responder.node_id)
            .await?,
        Vec::new()
    );
    Ok(())
}

pub async fn f343_a_stream_violated_resolve_completes_a_call_nobody_claimed_and_is_stale_for_a_call_that_ended_or_is_not_there<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_channel_call(backend).await?;

    assert!(matches!(
        backend.resolve(violated(call.call_id, too_large())).await?,
        Transition::Applied(_)
    ));

    let record = record_of(backend, &call.call_id).await?;
    assert_eq!(
        (record.state, record.outcome),
        (
            CallState::Completed,
            Some(Outcome {
                executed: Executed::No.into(),
                call_id: call.call_id.to_string(),
                ..too_large()
            })
        ),
        "a call that has no attempt ends at once with the outcome the core decided"
    );
    assert_eq!(
        backend.resolve(violated(call.call_id, too_large())).await?,
        Transition::Stale
    );
    assert_eq!(
        backend
            .resolve(violated(CallId::generate(), too_large()))
            .await?,
        Transition::Stale
    );
    Ok(())
}

pub async fn f344_the_stream_violated_resolve_refuses_a_target_a_continuation_an_outcome_and_a_call_it_does_not_end<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = running_stream(&fixture).await?;
    let plain = new_call(&chat(), backend.now().await?);
    backend.admit(plain.clone()).await?;
    let before = record_of(backend, &running.call_id()).await?;
    let reason = ResolveReason::StreamViolated {
        outcome: too_large(),
    };

    for (what, resolve) in [
        (
            "an attempt",
            of_attempt(reason.clone(), &running.attempt(), Next::Final),
        ),
        (
            "a continuation that is not final",
            of_call(
                reason.clone(),
                running.call_id(),
                Next::RetryAt(later(before.admitted_at, IDLE_TIMEOUT)),
            ),
        ),
        (
            "a call that is not a streaming call",
            stream_end(reason.clone(), plain.call_id),
        ),
        (
            "an unclaimed attempt",
            Resolve {
                reason: reason.clone(),
                target: ResolveTarget::Unclaimed {
                    call_id: running.call_id(),
                    attempt: ostrel_gateway_proto::identifiers::AttemptNumber::FIRST,
                },
                next: Next::Final,
            },
        ),
        (
            "an outcome that is neither REJECTED nor RESPONDER_FAILED",
            violated(
                running.call_id(),
                Outcome {
                    code: OutcomeCode::Cancelled.into(),
                    ..Outcome::default()
                },
            ),
        ),
    ] {
        let refused = backend.resolve(resolve).await;
        assert!(
            matches!(refused, Err(BackendError::Invalid { .. })),
            "StreamViolated of {what} is invalid: {refused:?}"
        );
    }
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        before,
        "a refusal writes nothing"
    );
    assert_eq!(
        record_of(backend, &plain.call_id).await?.state,
        CallState::Admitted
    );
    Ok(())
}

pub async fn f345_an_item_appended_before_the_claim_arms_no_idle_entry_and_the_claim_arms_it_from_the_claim<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = streaming_call(ExchangePattern::Channel, backend.now().await?);
    super::scenarios::queue(backend, &call).await?;
    backend.grant(&up(&call), 3, 100).await?;
    backend.append(&up(&call), item(1, "a")).await?;

    fixture.clock().advance(IDLE_TIMEOUT * 2)?;
    assert_eq!(
        claim_idle(backend).await?.1,
        Vec::new(),
        "an item taken while the call waited for a responder armed no idle entry"
    );
    assert_eq!(
        backend
            .resolve(stream_end(ResolveReason::StreamIdle, call.call_id))
            .await?,
        Transition::Stale,
        "a stream nobody has taken up is not idle, however long it waits"
    );

    let responder = registration(
        &session("responder-session"),
        NodeId::generate(),
        &group(GROUP),
        std::slice::from_ref(&call.op),
    );
    backend.register(responder.clone()).await?;
    let claimed = backend
        .claim_invocations(claim_request(&responder, "claim-1", 1))
        .await?;
    assert_eq!(claimed.invocations.len(), 1, "the call is still claimable");
    let claimed_at = backend.now().await?;
    fixture.clock().advance(IDLE_TIMEOUT / 2)?;
    backend.append(&up(&call), item(2, "b")).await?;
    let moved_at = backend.now().await?;
    fixture
        .clock()
        .set(earlier(later(claimed_at, IDLE_TIMEOUT), ONE_MICROSECOND))?;
    assert_eq!(
        claim_idle(backend).await?.1,
        Vec::new(),
        "the claim armed the entry, and the item after it moved it past the first timeout"
    );
    fixture.clock().set(later(moved_at, IDLE_TIMEOUT))?;
    assert_eq!(
        subjects(&claim_idle(backend).await?.1),
        vec![(ExpiryKind::StreamIdle, ExpirySubject::Call(call.call_id))],
        "an idle timeout after the last item taken while claimed"
    );
    Ok(())
}

/// How many items the reader of `f346` grants at a time.
const SLOW_READER_WINDOW: u64 = 4;

/// How many items the reader of `f346` consumes between two attempts of the writer to fill the window.
const SLOW_READER_ROUNDS: u64 = 12;

pub async fn f346_a_channel_whose_reader_is_slow_holds_no_more_entries_than_the_window_the_reader_granted<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_channel_call(backend).await?;
    let unbounded_bytes = 1_000_000;
    backend
        .grant(&up(&call), SLOW_READER_WINDOW, unbounded_bytes)
        .await?;

    let mut next = 1;
    for round in 1..=SLOW_READER_ROUNDS {
        let mut taken = 0;
        loop {
            let answered = backend.append(&up(&call), item(next, "x")).await?;
            if answered == AppendResult::NoCredit {
                break;
            }
            assert_eq!(
                answered,
                AppendResult::Ok,
                "round {round}: an item within the grant is taken"
            );
            next += 1;
            taken += 1;
        }
        assert_eq!(
            taken,
            if round == 1 { SLOW_READER_WINDOW } else { 1 },
            "round {round}: a fast writer fills the room the reader left and no more"
        );
        assert_eq!(
            u64::try_from(read_all(backend, &up(&call)).await?.len()).unwrap_or(u64::MAX),
            SLOW_READER_WINDOW,
            "round {round}: the channel holds exactly the window while its reader consumes one item at a time"
        );

        let consumed = round;
        backend.read(&up(&call), consumed + 1, 1000).await?;
        backend
            .grant(&up(&call), consumed + SLOW_READER_WINDOW, unbounded_bytes)
            .await?;
    }
    assert_eq!(
        backend.stream_state(&up(&call)).await?.last_seq,
        SLOW_READER_WINDOW + SLOW_READER_ROUNDS - 1,
        "the writer sent as many items as the reader made room for"
    );
    Ok(())
}

pub async fn f407_an_item_is_charged_the_bytes_it_says_whatever_its_payload_holds<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_channel_call(backend).await?;
    let envelope = "a payload far longer than the bytes it is charged";

    backend.grant(&up(&call), 4, 10).await?;
    assert_eq!(
        backend
            .append(&up(&call), charged_item(1, envelope, 10))
            .await?,
        AppendResult::Ok,
        "an item charged exactly the bytes granted is taken, though its payload is longer"
    );
    assert_eq!(
        backend.stream_state(&up(&call)).await?,
        state(4, 10, 1, 10, false, false),
        "the bytes appended are the bytes charged, never the payload's length"
    );
    assert_eq!(
        backend.append(&up(&call), charged_item(2, "x", 1)).await?,
        AppendResult::NoCredit,
        "one byte charged past the bytes granted is refused"
    );
    assert_eq!(
        backend
            .append(&up(&call), charged_item(2, envelope, 0))
            .await?,
        AppendResult::Ok,
        "an item charged nothing is taken where the bytes granted are used up"
    );
    assert_eq!(
        backend.stream_state(&up(&call)).await?,
        state(4, 10, 2, 10, false, false),
        "an item charged nothing adds no bytes"
    );
    assert_eq!(
        read_all(backend, &up(&call)).await?,
        vec![charged_item(1, envelope, 10), charged_item(2, envelope, 0)],
        "a read returns each item with the bytes it was charged"
    );
    Ok(())
}
