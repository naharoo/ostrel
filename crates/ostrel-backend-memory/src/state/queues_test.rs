use ostrel_proto::identifiers::CallId;

use super::*;
use crate::state::test_support::{attempt, create, group, op, ts};

fn ship() -> OpId {
    op("acme.orders.v1.Orders/Ship")
}

fn invocation(op: &OpId, group_name: &str) -> QueuedInvocation {
    QueuedInvocation {
        op: op.clone(),
        group: group(group_name),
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
            let queued = invocation(op, group_name);
            queues.enqueue(queued.clone(), ts(100));
            queued
        })
        .collect()
}

#[test]
fn an_empty_queue_yields_nothing() {
    let mut queues = QueuesState::default();

    assert_eq!(
        queues.take(&[create()], &group("default"), max(5), ts(0)),
        Vec::new()
    );
}

#[test]
fn a_take_returns_at_most_max_invocations_oldest_first_and_removes_them() {
    let mut queues = QueuesState::default();
    let create = create();
    let queued = enqueued(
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
        max(2),
        ts(0),
    );
    let rest = queues.take(
        std::slice::from_ref(&create),
        &group("default"),
        max(5),
        ts(0),
    );

    assert_eq!(first, queued[..2].to_vec());
    assert_eq!(rest, queued[2..].to_vec());
}

#[test]
fn a_take_reads_only_the_queues_of_the_given_group_and_ops() {
    let mut queues = QueuesState::default();
    let create = create();
    let ship = ship();
    let queued = enqueued(
        &mut queues,
        &[(&create, "other"), (&ship, "default"), (&create, "default")],
    );

    let taken = queues.take(
        std::slice::from_ref(&create),
        &group("default"),
        max(5),
        ts(0),
    );

    assert_eq!(taken, vec![queued[2].clone()]);
}

#[test]
fn each_round_takes_the_head_of_every_op_oldest_head_first() {
    let mut queues = QueuesState::default();
    let create = create();
    let ship = ship();
    let queued = enqueued(
        &mut queues,
        &[
            (&ship, "default"),
            (&create, "default"),
            (&create, "default"),
            (&ship, "default"),
            (&create, "default"),
        ],
    );

    let taken = queues.take(&[create, ship], &group("default"), max(5), ts(0));

    assert_eq!(
        taken,
        vec![
            queued[0].clone(),
            queued[1].clone(),
            queued[3].clone(),
            queued[2].clone(),
            queued[4].clone(),
        ]
    );
}

#[test]
fn a_round_cut_short_by_max_takes_the_oldest_heads() {
    let mut queues = QueuesState::default();
    let create = create();
    let ship = ship();
    let queued = enqueued(
        &mut queues,
        &[
            (&create, "default"),
            (&create, "default"),
            (&ship, "default"),
        ],
    );

    let taken = queues.take(&[ship, create], &group("default"), max(1), ts(0));

    assert_eq!(taken, vec![queued[0].clone()]);
}

#[test]
fn an_invocation_is_not_taken_once_its_queue_expiry_has_come_and_stays_queued() {
    let mut queues = QueuesState::default();
    let create = create();
    let expiring = invocation(&create, "default");
    let lasting = invocation(&create, "default");
    queues.enqueue(expiring.clone(), ts(10));
    queues.enqueue(lasting.clone(), ts(20));

    let at_expiry = queues.take(
        std::slice::from_ref(&create),
        &group("default"),
        max(5),
        ts(10),
    );
    let before_expiry = queues.take(
        std::slice::from_ref(&create),
        &group("default"),
        max(5),
        ts(9),
    );

    assert_eq!(at_expiry, vec![lasting]);
    assert_eq!(
        before_expiry,
        vec![expiring],
        "the expired invocation stayed queued for its Queue reaper"
    );
}

#[test]
fn removing_an_invocation_takes_it_out_of_its_queue_only() {
    let mut queues = QueuesState::default();
    let create = create();
    let queued = enqueued(&mut queues, &[(&create, "default"), (&create, "default")]);

    queues.remove(&queued[0]);
    queues.remove(&invocation(&create, "default"));
    queues.remove(&invocation(&create, "absent"));

    assert_eq!(
        queues.take(
            std::slice::from_ref(&create),
            &group("default"),
            max(5),
            ts(0)
        ),
        vec![queued[1].clone()]
    );
}
