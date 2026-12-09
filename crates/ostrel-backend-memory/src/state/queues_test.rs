use std::num::NonZeroU32;

use ostrel_proto::identifiers::CallId;

use super::*;
use crate::state::test_support::{attempt, create, group, op, ts};

fn session() -> SessionId {
    SessionId::try_from("s1").unwrap()
}

fn ship() -> OpId {
    op("acme.orders.v1.Orders/Ship")
}

fn invocation(op: &OpId, group_name: &str) -> QueuedInvocation {
    QueuedInvocation {
        op: op.clone(),
        group: QueueGroup::Group(group(group_name)),
        attempt_ref: attempt(CallId::generate(), 1),
    }
}

fn max(count: u32) -> NonZeroU32 {
    NonZeroU32::new(count).unwrap()
}

/// Enqueues one invocation per `(op, group)` in order, each expiring at 100.
fn enqueued(queues: &mut QueuesState, of: &[(&OpId, &str)]) -> Vec<QueuedInvocation> {
    of.iter()
        .map(|(op, group_name)| {
            let added = invocation(op, group_name);
            queues.enqueue(added.clone(), ts(100), None, None, ts(0));
            added
        })
        .collect()
}

#[test]
fn an_empty_queue_yields_nothing() {
    let mut queues = QueuesState::default();

    assert_eq!(
        queues.take(&[create()], &group("default"), &session(), max(5), ts(0)),
        Vec::new()
    );
}

#[test]
fn a_take_returns_at_most_max_invocations_oldest_first_and_removes_them() {
    let mut queues = QueuesState::default();
    let create = create();
    let added = enqueued(
        &mut queues,
        &[
            (&create, "default"),
            (&create, "default"),
            (&create, "default"),
        ],
    );

    let first = queues.take(
        std::slice::from_ref(&create),
        &group("default"),
        &session(),
        max(2),
        ts(0),
    );
    let rest = queues.take(
        std::slice::from_ref(&create),
        &group("default"),
        &session(),
        max(5),
        ts(0),
    );

    assert_eq!(first, added[..2].to_vec());
    assert_eq!(rest, added[2..].to_vec());
}

#[test]
fn a_take_reads_only_the_queues_of_the_given_group_and_ops() {
    let mut queues = QueuesState::default();
    let create = create();
    let ship = ship();
    let added = enqueued(
        &mut queues,
        &[(&create, "other"), (&ship, "default"), (&create, "default")],
    );

    let taken = queues.take(
        std::slice::from_ref(&create),
        &group("default"),
        &session(),
        max(5),
        ts(0),
    );

    assert_eq!(taken, vec![added[2].clone()]);
}

#[test]
fn each_round_takes_the_head_of_every_op_oldest_head_first() {
    let mut queues = QueuesState::default();
    let create = create();
    let ship = ship();
    let added = enqueued(
        &mut queues,
        &[
            (&create, "default"),
            (&create, "default"),
            (&create, "default"),
            (&ship, "default"),
            (&ship, "default"),
        ],
    );

    let taken = queues.take(
        &[create, ship],
        &group("default"),
        &session(),
        max(5),
        ts(0),
    );

    assert_eq!(
        taken,
        vec![
            added[0].clone(),
            added[3].clone(),
            added[1].clone(),
            added[4].clone(),
            added[2].clone(),
        ],
        "rounds of one head per op, not one queue after another or all by age"
    );
}

#[test]
fn a_round_cut_short_by_max_takes_the_oldest_heads() {
    let mut queues = QueuesState::default();
    let create = create();
    let ship = ship();
    let added = enqueued(
        &mut queues,
        &[
            (&create, "default"),
            (&create, "default"),
            (&ship, "default"),
        ],
    );

    let taken = queues.take(
        &[ship, create],
        &group("default"),
        &session(),
        max(1),
        ts(0),
    );

    assert_eq!(taken, vec![added[0].clone()]);
}

#[test]
fn an_invocation_is_not_taken_once_its_queue_expiry_has_come_and_stays_queued() {
    let mut queues = QueuesState::default();
    let create = create();
    let expiring = invocation(&create, "default");
    let lasting = invocation(&create, "default");
    queues.enqueue(expiring.clone(), ts(10), None, None, ts(0));
    queues.enqueue(lasting.clone(), ts(20), None, None, ts(0));

    let at_expiry = queues.take(
        std::slice::from_ref(&create),
        &group("default"),
        &session(),
        max(5),
        ts(10),
    );
    let before_expiry = queues.take(
        std::slice::from_ref(&create),
        &group("default"),
        &session(),
        max(5),
        ts(9),
    );

    assert_eq!(at_expiry, vec![lasting]);
    assert_eq!(
        before_expiry,
        vec![expiring],
        "the expired invocation stayed added for its Queue reaper"
    );
}

#[test]
fn removing_an_invocation_takes_it_out_of_its_queue_only() {
    let mut queues = QueuesState::default();
    let create = create();
    let added = enqueued(&mut queues, &[(&create, "default"), (&create, "default")]);

    queues.remove(&added[0]);
    queues.remove(&invocation(&create, "default"));
    queues.remove(&invocation(&create, "absent"));

    assert_eq!(
        queues.take(
            std::slice::from_ref(&create),
            &group("default"),
            &session(),
            max(5),
            ts(0)
        ),
        vec![added[1].clone()]
    );
}

#[test]
fn an_invocation_that_avoids_a_session_is_kept_from_it_for_one_second_and_never_from_another() {
    let other = SessionId::try_from("s2").unwrap();
    let mut queues = QueuesState::default();
    let avoiding = invocation(&create(), "default");
    queues.enqueue(
        avoiding.clone(),
        ts(5_000_000),
        Some(session()),
        None,
        ts(0),
    );
    let ops = [create()];
    let default = group("default");

    assert_eq!(
        queues.take(&ops, &default, &session(), max(1), ts(999_999)),
        Vec::new(),
        "the avoided Session finds nothing while the invocation is younger than a second"
    );
    assert_eq!(
        queues.take(&ops, &default, &other, max(1), ts(999_999)),
        vec![avoiding.clone()],
        "another Session takes it at once"
    );

    queues.enqueue(
        avoiding.clone(),
        ts(5_000_000),
        Some(session()),
        None,
        ts(0),
    );
    assert_eq!(
        queues.take(&ops, &default, &session(), max(1), ts(1_000_000)),
        vec![avoiding],
        "the avoided Session is allowed it once it is a second old"
    );
}

fn unassigned(op: &OpId) -> QueuedInvocation {
    QueuedInvocation {
        op: op.clone(),
        group: QueueGroup::Unassigned,
        attempt_ref: attempt(CallId::generate(), 1),
    }
}

fn round(
    queues: &mut QueuesState,
    ops: &[OpId],
    group_name: &str,
    room: usize,
    admits: impl Fn(&OpId, &AttemptRef) -> bool,
) -> Vec<QueuedInvocation> {
    let session = session();
    let group = group(group_name);
    let taker = Taker {
        ops,
        group: &group,
        session: &session,
        now: ts(0),
    };
    queues.take_round(
        &mut Sweep::begin(ClaimCursors::default()),
        &taker,
        room,
        admits,
    )
}

#[test]
fn an_unassigned_invocation_is_taken_by_whichever_group_asks_first_and_only_once() {
    let mut queues = QueuesState::default();
    let create = create();
    let waiting = unassigned(&create);
    queues.enqueue(waiting.clone(), ts(100), None, None, ts(0));

    let first = round(
        &mut queues,
        std::slice::from_ref(&create),
        "blue",
        5,
        |_, _| true,
    );
    let second = round(
        &mut queues,
        std::slice::from_ref(&create),
        "green",
        5,
        |_, _| true,
    );

    assert_eq!(first, vec![waiting]);
    assert_eq!(second, Vec::new());
}

#[test]
fn a_group_queue_and_the_unassigned_queue_are_taken_oldest_first() {
    let mut queues = QueuesState::default();
    let create = create();
    let older = unassigned(&create);
    let newer = invocation(&create, "blue");
    queues.enqueue(older.clone(), ts(100), None, None, ts(0));
    queues.enqueue(newer.clone(), ts(100), None, None, ts(0));

    let taken = queues.take(
        std::slice::from_ref(&create),
        &group("blue"),
        &session(),
        max(5),
        ts(0),
    );

    assert_eq!(taken, vec![older, newer]);
}

#[test]
fn an_unassigned_invocation_with_allowed_groups_is_taken_by_those_groups_only() {
    let mut queues = QueuesState::default();
    let create = create();
    let preferred = unassigned(&create);
    queues.enqueue(
        preferred.clone(),
        ts(100),
        None,
        Some(vec![group("blue"), group("green")]),
        ts(0),
    );

    let red = round(
        &mut queues,
        std::slice::from_ref(&create),
        "red",
        5,
        |_, _| true,
    );
    let green = round(
        &mut queues,
        std::slice::from_ref(&create),
        "green",
        5,
        |_, _| true,
    );

    assert_eq!((red, green), (Vec::new(), vec![preferred]));
}

#[test]
fn an_invocation_the_gate_refuses_stays_queued_and_the_next_one_it_accepts_is_taken() {
    let mut queues = QueuesState::default();
    let create = create();
    let refused = invocation(&create, "blue");
    let accepted = invocation(&create, "blue");
    queues.enqueue(refused.clone(), ts(100), None, None, ts(0));
    queues.enqueue(accepted.clone(), ts(100), None, None, ts(0));

    let gated = round(
        &mut queues,
        std::slice::from_ref(&create),
        "blue",
        5,
        |_, attempt| *attempt != refused.attempt_ref,
    );
    let ungated = round(
        &mut queues,
        std::slice::from_ref(&create),
        "blue",
        5,
        |_, _| true,
    );

    assert_eq!(gated, vec![accepted]);
    assert_eq!(
        ungated,
        vec![refused],
        "what the gate refused is still queued"
    );
}

#[test]
fn a_round_takes_no_more_than_the_room_it_is_given() {
    let mut queues = QueuesState::default();
    let create = create();
    let ship = ship();
    let added = enqueued(&mut queues, &[(&create, "blue"), (&ship, "blue")]);

    let taken = round(&mut queues, &[create, ship], "blue", 1, |_, _| true);

    assert_eq!(taken, vec![added[0].clone()]);
}

#[test]
fn an_unassigned_invocation_that_allows_no_group_is_taken_by_none() {
    let mut queues = QueuesState::default();
    let create = create();
    let nobody = unassigned(&create);
    queues.enqueue(nobody, ts(100), None, Some(Vec::new()), ts(0));

    let taken = round(
        &mut queues,
        std::slice::from_ref(&create),
        "blue",
        5,
        |_, _| true,
    );

    assert_eq!(taken, Vec::new());
}
