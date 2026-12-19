use std::num::NonZeroU32;

use ostrel_gateway_proto::identifiers::CallId;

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
            queues.enqueue(added.clone(), ts(100), None, None, None, ts(0));
            added
        })
        .collect()
}

#[test]
fn the_depth_of_a_queue_is_the_invocations_it_holds_and_an_emptied_queue_has_none() {
    let mut queues = QueuesState::default();
    let (create, ship) = (create(), ship());
    let added = enqueued(
        &mut queues,
        &[(&create, "default"), (&create, "default"), (&ship, "other")],
    );
    queues.enqueue(
        QueuedInvocation {
            group: QueueGroup::Unassigned,
            ..invocation(&create, "default")
        },
        ts(100),
        None,
        None,
        None,
        ts(0),
    );

    assert_eq!(
        queues.depths(),
        BTreeMap::from([
            ((create.clone(), QueueGroup::Group(group("default"))), 2),
            ((create.clone(), QueueGroup::Unassigned), 1),
            ((ship.clone(), QueueGroup::Group(group("other"))), 1),
        ])
    );

    queues.remove(&added[2]);
    assert_eq!(
        queues
            .depths()
            .get(&(ship, QueueGroup::Group(group("other")))),
        None
    );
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
    queues.enqueue(expiring.clone(), ts(10), None, None, None, ts(0));
    queues.enqueue(lasting.clone(), ts(20), None, None, None, ts(0));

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
        labels: &BTreeMap::new(),
        now: ts(0),
    };
    queues.take_round(
        &mut Sweep::begin(Positions::default()),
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
    queues.enqueue(waiting.clone(), ts(100), None, None, None, ts(0));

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
    queues.enqueue(older.clone(), ts(100), None, None, None, ts(0));
    queues.enqueue(newer.clone(), ts(100), None, None, None, ts(0));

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
        None,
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
    queues.enqueue(refused.clone(), ts(100), None, None, None, ts(0));
    queues.enqueue(accepted.clone(), ts(100), None, None, None, ts(0));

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
    queues.enqueue(nobody, ts(100), None, Some(Vec::new()), None, ts(0));

    let taken = round(
        &mut queues,
        std::slice::from_ref(&create),
        "blue",
        5,
        |_, _| true,
    );

    assert_eq!(taken, Vec::new());
}

/// Takes two rounds from one sweep of the queues of `ops` in the group `default`: `first` admits what the first
/// round may take, `later` what the second may.
fn two_rounds(
    queues: &mut QueuesState,
    ops: &[OpId],
    room: usize,
    start: Positions,
    later: impl Fn(&OpId, &AttemptRef) -> bool,
) -> (
    Vec<QueuedInvocation>,
    Vec<QueuedInvocation>,
    Option<Positions>,
) {
    let session = session();
    let default = group("default");
    let taker = Taker {
        ops,
        group: &default,
        session: &session,
        labels: &BTreeMap::new(),
        now: ts(0),
    };
    let mut sweep = Sweep::begin(start);
    let first = queues.take_round(&mut sweep, &taker, room, |_, _| true);
    let second = queues.take_round(&mut sweep, &taker, room, later);
    (first, second, sweep.finish())
}

/// Three ops, one entry each of the first two queues and `behind` of the third, enqueued in that order.
fn three_ops(queues: &mut QueuesState, behind: usize) -> [OpId; 3] {
    let ops = [create(), ship(), op("acme.orders.v1.Orders/Amend")];
    let mut order = vec![(&ops[0], "default"), (&ops[1], "default")];
    order.extend(std::iter::repeat_n((&ops[2], "default"), behind));
    enqueued(queues, &order);
    ops
}

#[test]
fn a_retained_head_that_is_no_longer_admitted_is_counted_as_passed_with_the_entries_behind_it() {
    let mut queues = QueuesState::default();
    let ops = three_ops(&mut queues, 257);

    let (first, second, positions) =
        two_rounds(&mut queues, &ops, 2, Positions::default(), |op, _| {
            *op != ops[2]
        });

    assert_eq!(
        (first.len(), second.len()),
        (2, 0),
        "two heads are taken, the third stays retained and is then refused"
    );
    let mut expected = BTreeMap::new();
    for op in &ops {
        expected.insert(
            (op.clone(), Place::Group(group("default"))),
            Position::Ended,
        );
        expected.insert((op.clone(), Place::Unassigned), Position::Ended);
    }
    expected.insert(
        (ops[2].clone(), Place::Group(group("default"))),
        Position::After(258),
    );
    assert_eq!(
        positions,
        Some(Positions(expected)),
        "the retained head and 255 entries are passed, 256 in all, the next is left for the next claim, and the \
         queues read to their end are recorded as ended"
    );
}

#[test]
fn a_retained_head_that_is_no_longer_admitted_does_not_stop_a_queue_that_ends_exactly_at_the_bound()
{
    let mut queues = QueuesState::default();
    let ops = three_ops(&mut queues, 256);

    let (_, second, positions) = two_rounds(&mut queues, &ops, 2, Positions::default(), |op, _| {
        *op != ops[2]
    });

    assert_eq!(
        (second, positions),
        (Vec::new(), None),
        "256 passed is the bound and no more: the claim has not stopped"
    );
}

#[test]
fn a_claim_that_goes_on_from_a_position_reads_only_the_entries_after_it() {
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
    let key = (create.clone(), Place::Group(group("default")));
    let start = Positions(BTreeMap::from([(key, Position::After(1))]));

    let (first, _, positions) = two_rounds(&mut queues, &[create], 1, start, |_, _| true);

    assert_eq!(
        (first, positions),
        (vec![added[1].clone()], None),
        "the entry of the position and what is before it are not read"
    );
}

#[test]
fn a_queue_a_continuation_says_ended_is_not_read_again() {
    let mut queues = QueuesState::default();
    let create = create();
    let added = enqueued(&mut queues, &[(&create, "default")]);
    let key = (create.clone(), Place::Group(group("default")));
    let start = Positions(BTreeMap::from([(key, Position::Ended)]));

    let (first, second, positions) = two_rounds(&mut queues, &[create], 1, start, |_, _| true);

    assert_eq!(
        (first, second, positions),
        (Vec::new(), Vec::new(), None),
        "{added:?} stays queued for the next claim that starts at the head"
    );
}

#[test]
fn a_claim_that_stops_keeps_the_position_it_was_given_for_a_queue_it_did_not_read() {
    let mut queues = QueuesState::default();
    let ops = [create(), ship()];
    enqueued(&mut queues, &[(&ops[0], "default")]);
    enqueued(&mut queues, &vec![(&ops[1], "default"); 258]);
    let unread = (op("acme.orders.v1.Orders/Cancel"), Place::Unassigned);
    let start = Positions(BTreeMap::from([(unread.clone(), Position::After(9))]));

    let (_, _, positions) = two_rounds(&mut queues, &ops, 1, start, |op, _| *op != ops[1]);

    let kept = positions.map(|positions| positions.0.get(&unread).copied());
    assert_eq!(kept, Some(Some(Position::After(9))));
}

#[test]
fn positions_are_served_by_a_registration_only_for_queues_of_its_ops_in_its_group_or_unassigned() {
    let registration = crate::state::test_support::registration("s1", "blue", &[ship()]);
    let amend = op("acme.orders.v1.Orders/Amend");
    let positions = |queues: &[(&OpId, Place)]| {
        Positions(
            queues
                .iter()
                .map(|(op, place)| (((*op).clone(), place.clone()), Position::Ended))
                .collect(),
        )
    };
    let blue = || Place::Group(group("blue"));

    let served = positions(&[(&ship(), blue()), (&ship(), Place::Unassigned)]);
    let other_group = positions(&[(&ship(), blue()), (&ship(), Place::Group(group("green")))]);
    let other_op = positions(&[(&ship(), Place::Unassigned), (&amend, Place::Unassigned)]);

    assert_eq!(
        (
            served.are_served_by(&registration),
            Positions::default().are_served_by(&registration),
            other_group.are_served_by(&registration),
            other_op.are_served_by(&registration),
        ),
        (true, true, false, false)
    );
}
