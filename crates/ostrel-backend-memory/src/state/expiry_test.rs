use ostrel_backend::types::ExpirySubjectKind;
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId, GroupName};

use super::*;

fn ts(unix_micros: i64) -> Ts {
    Ts::try_from(unix_micros).unwrap()
}

fn batch(size: u32) -> NonZeroU32 {
    NonZeroU32::new(size).unwrap()
}

fn subjects(claimed: &[Expired]) -> Vec<ExpirySubject> {
    claimed
        .iter()
        .map(|entry| entry.subject().clone())
        .collect()
}

#[test]
fn a_node_lease_entry_is_about_its_node_and_named_after_it() {
    let node_id = NodeId::generate();

    let entry = node_lease(node_id);

    assert_eq!(entry.kind(), ExpiryKind::NodeLease);
    assert_eq!(entry.subject(), &ExpirySubject::Node(node_id));
    assert_eq!(entry.subject().kind(), ExpirySubjectKind::Node);
    assert_eq!(entry.id().as_str(), node_id.to_string());
}

#[test]
fn nothing_is_claimed_before_it_is_due() {
    let mut expiry = ExpiryState::default();
    expiry.schedule(node_lease(NodeId::generate()), ts(10));

    assert_eq!(
        claimed(&mut expiry, ExpiryKind::NodeLease, ts(9), batch(5), ts(40)),
        Vec::new()
    );
}

#[test]
fn an_entry_is_claimable_exactly_when_it_is_due() {
    let mut expiry = ExpiryState::default();
    let node_id = NodeId::generate();
    expiry.schedule(node_lease(node_id), ts(10));

    let claimed = claimed(&mut expiry, ExpiryKind::NodeLease, ts(10), batch(5), ts(40));

    assert_eq!(subjects(&claimed), vec![ExpirySubject::Node(node_id)]);
}

#[test]
fn a_claimed_entry_is_hidden_until_the_claim_ends_and_then_reappears() {
    let mut expiry = ExpiryState::default();
    let node_id = NodeId::generate();
    expiry.schedule(node_lease(node_id), ts(10));
    claimed(&mut expiry, ExpiryKind::NodeLease, ts(10), batch(5), ts(40));

    let while_hidden = claimed(&mut expiry, ExpiryKind::NodeLease, ts(39), batch(5), ts(70));
    let after_the_claim = claimed(&mut expiry, ExpiryKind::NodeLease, ts(40), batch(5), ts(70));

    assert_eq!(while_hidden, Vec::new());
    assert_eq!(
        subjects(&after_the_claim),
        vec![ExpirySubject::Node(node_id)]
    );
}

#[test]
fn a_claim_takes_at_most_a_batch_of_the_earliest_entries() {
    let mut expiry = ExpiryState::default();
    let first = NodeId::generate();
    let second = NodeId::generate();
    let third = NodeId::generate();
    expiry.schedule(node_lease(third), ts(3));
    expiry.schedule(node_lease(first), ts(1));
    expiry.schedule(node_lease(second), ts(2));

    let taken = claimed(&mut expiry, ExpiryKind::NodeLease, ts(5), batch(2), ts(40));
    let rest = claimed(&mut expiry, ExpiryKind::NodeLease, ts(5), batch(2), ts(40));

    assert_eq!(
        subjects(&taken),
        vec![ExpirySubject::Node(first), ExpirySubject::Node(second)]
    );
    assert_eq!(subjects(&rest), vec![ExpirySubject::Node(third)]);
}

#[test]
fn scheduling_an_entry_again_moves_it() {
    let mut expiry = ExpiryState::default();
    let node_id = NodeId::generate();
    expiry.schedule(node_lease(node_id), ts(10));

    expiry.schedule(node_lease(node_id), ts(20));

    assert_eq!(
        claimed(&mut expiry, ExpiryKind::NodeLease, ts(15), batch(5), ts(40)),
        Vec::new()
    );
    assert_eq!(
        claimed(&mut expiry, ExpiryKind::NodeLease, ts(20), batch(5), ts(40)).len(),
        1
    );
}

#[test]
fn bringing_an_entry_forward_makes_it_due_earlier() {
    let mut expiry = ExpiryState::default();
    let node_id = NodeId::generate();
    let entry = node_lease(node_id);
    expiry.schedule(entry.clone(), ts(10));

    expiry.bring_forward(ExpiryKind::NodeLease, entry.id(), ts(4));

    assert_eq!(
        subjects(&claimed(
            &mut expiry,
            ExpiryKind::NodeLease,
            ts(4),
            batch(5),
            ts(40)
        )),
        vec![ExpirySubject::Node(node_id)]
    );
}

#[test]
fn bringing_an_entry_forward_never_postpones_it() {
    let mut expiry = ExpiryState::default();
    let entry = node_lease(NodeId::generate());
    expiry.schedule(entry.clone(), ts(10));

    expiry.bring_forward(ExpiryKind::NodeLease, entry.id(), ts(20));

    assert_eq!(
        claimed(&mut expiry, ExpiryKind::NodeLease, ts(10), batch(5), ts(40)).len(),
        1
    );
}

#[test]
fn bringing_an_absent_entry_forward_adds_nothing() {
    let mut expiry = ExpiryState::default();
    let absent = node_lease(NodeId::generate());
    expiry.schedule(node_lease(NodeId::generate()), ts(10));

    expiry.bring_forward(ExpiryKind::NodeLease, absent.id(), ts(1));
    expiry.bring_forward(ExpiryKind::CallDeadline, absent.id(), ts(1));

    assert_eq!(
        claimed(&mut expiry, ExpiryKind::NodeLease, ts(9), batch(5), ts(40)),
        Vec::new()
    );
}

#[test]
fn a_kind_without_entries_claims_nothing() {
    let mut expiry = ExpiryState::default();
    expiry.schedule(node_lease(NodeId::generate()), ts(1));

    assert_eq!(
        claimed(
            &mut expiry,
            ExpiryKind::CallDeadline,
            ts(5),
            batch(5),
            ts(40)
        ),
        Vec::new()
    );
}

#[test]
fn a_call_entry_is_about_its_call_and_named_after_it() {
    let call_id = CallId::generate();

    let entry = call_entry(ExpiryKind::Dispatch, call_id);

    assert_eq!(entry.kind(), ExpiryKind::Dispatch);
    assert_eq!(entry.subject(), &ExpirySubject::Call(call_id));
    assert_eq!(entry.id().as_str(), call_id.to_string());
}

#[test]
fn an_attempt_entry_is_about_its_attempt_and_named_after_its_call_branch_and_number() {
    let call_id = CallId::generate();
    let unicast = AttemptRef {
        call_id,
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    };
    let branch = AttemptRef {
        branch: Branch::Group("eu".parse::<GroupName>().unwrap()),
        attempt: AttemptNumber::try_from(2).unwrap(),
        ..unicast
    };

    let entry = attempt_entry(ExpiryKind::Queue, &unicast);

    assert_eq!(entry.kind(), ExpiryKind::Queue);
    assert_eq!(entry.subject(), &ExpirySubject::Attempt(unicast));
    assert_eq!(entry.id().as_str(), format!("{call_id}//1"));
    assert_eq!(
        attempt_entry(ExpiryKind::AttemptLease, &branch)
            .id()
            .as_str(),
        format!("{call_id}/eu/2")
    );
}

#[test]
fn a_removed_entry_is_never_claimed() {
    let mut expiry = ExpiryState::default();
    let removed = CallId::generate();
    let kept = CallId::generate();
    expiry.schedule(call_entry(ExpiryKind::Dispatch, removed), ts(5));
    expiry.schedule(call_entry(ExpiryKind::Dispatch, kept), ts(5));

    expiry.remove(&call_entry(ExpiryKind::Dispatch, removed));

    assert_eq!(
        subjects(&claimed(
            &mut expiry,
            ExpiryKind::Dispatch,
            ts(5),
            batch(5),
            ts(40)
        )),
        vec![ExpirySubject::Call(kept)]
    );
}

#[test]
fn removing_an_entry_leaves_the_entries_of_other_kinds() {
    let mut expiry = ExpiryState::default();
    let call_id = CallId::generate();
    expiry.schedule(call_entry(ExpiryKind::CallDeadline, call_id), ts(5));

    expiry.remove(&call_entry(ExpiryKind::Dispatch, call_id));

    assert_eq!(
        subjects(&claimed(
            &mut expiry,
            ExpiryKind::CallDeadline,
            ts(5),
            batch(5),
            ts(40)
        )),
        vec![ExpirySubject::Call(call_id)]
    );
}

#[test]
fn removing_an_absent_entry_changes_nothing() {
    let mut expiry = ExpiryState::default();
    let call_id = CallId::generate();
    expiry.schedule(call_entry(ExpiryKind::Dispatch, call_id), ts(5));

    expiry.remove(&call_entry(ExpiryKind::Dispatch, CallId::generate()));

    assert_eq!(
        subjects(&claimed(
            &mut expiry,
            ExpiryKind::Dispatch,
            ts(5),
            batch(5),
            ts(40)
        )),
        vec![ExpirySubject::Call(call_id)]
    );
}

#[test]
fn an_acked_entry_is_removed_even_while_claimed() {
    let mut expiry = ExpiryState::default();
    let claim = claim_id("claim");
    let entry = node_lease(NodeId::generate());
    expiry.schedule(entry.clone(), ts(10));
    claimed_by(
        &mut expiry,
        &claim,
        ExpiryKind::NodeLease,
        ts(10),
        batch(5),
        ts(40),
    );

    expiry.ack(
        ExpiryKind::NodeLease,
        &claim,
        std::slice::from_ref(entry.id()),
    );

    assert_eq!(
        claimed(&mut expiry, ExpiryKind::NodeLease, ts(40), batch(5), ts(70)),
        Vec::new()
    );
}

#[test]
fn acking_removes_only_the_given_entries() {
    let mut expiry = ExpiryState::default();
    let claim = claim_id("claim");
    let acked = node_lease(NodeId::generate());
    let kept = node_lease(NodeId::generate());
    expiry.schedule(acked.clone(), ts(10));
    expiry.schedule(kept.clone(), ts(10));
    claimed_by(
        &mut expiry,
        &claim,
        ExpiryKind::NodeLease,
        ts(10),
        batch(5),
        ts(40),
    );

    expiry.ack(
        ExpiryKind::NodeLease,
        &claim,
        std::slice::from_ref(acked.id()),
    );

    assert_eq!(
        subjects(&claimed(
            &mut expiry,
            ExpiryKind::NodeLease,
            ts(40),
            batch(5),
            ts(70)
        )),
        subjects(&[kept])
    );
}

#[test]
fn an_entry_nobody_claimed_is_not_removed_by_an_ack() {
    let mut expiry = ExpiryState::default();
    let claim = claim_id("claim");
    let entry = node_lease(NodeId::generate());
    expiry.schedule(entry.clone(), ts(10));

    expiry.ack(
        ExpiryKind::NodeLease,
        &claim,
        std::slice::from_ref(entry.id()),
    );

    assert_eq!(
        subjects(&claimed(
            &mut expiry,
            ExpiryKind::NodeLease,
            ts(10),
            batch(5),
            ts(40)
        )),
        subjects(&[entry])
    );
}

#[test]
fn an_entry_scheduled_again_after_its_claim_is_not_removed_by_an_ack() {
    let mut expiry = ExpiryState::default();
    let claim = claim_id("claim");
    let entry = node_lease(NodeId::generate());
    expiry.schedule(entry.clone(), ts(10));
    claimed_by(
        &mut expiry,
        &claim,
        ExpiryKind::NodeLease,
        ts(10),
        batch(5),
        ts(40),
    );
    expiry.schedule(entry.clone(), ts(20));

    expiry.ack(
        ExpiryKind::NodeLease,
        &claim,
        std::slice::from_ref(entry.id()),
    );

    assert_eq!(
        subjects(&claimed(
            &mut expiry,
            ExpiryKind::NodeLease,
            ts(20),
            batch(5),
            ts(50)
        )),
        subjects(&[entry])
    );
}

#[test]
fn an_entry_brought_forward_after_its_claim_is_not_removed_by_an_ack() {
    let mut expiry = ExpiryState::default();
    let claim = claim_id("claim");
    let entry = node_lease(NodeId::generate());
    expiry.schedule(entry.clone(), ts(10));
    claimed_by(
        &mut expiry,
        &claim,
        ExpiryKind::NodeLease,
        ts(10),
        batch(5),
        ts(40),
    );
    expiry.bring_forward(ExpiryKind::NodeLease, entry.id(), ts(15));

    expiry.ack(
        ExpiryKind::NodeLease,
        &claim,
        std::slice::from_ref(entry.id()),
    );

    assert_eq!(
        subjects(&claimed(
            &mut expiry,
            ExpiryKind::NodeLease,
            ts(15),
            batch(5),
            ts(50)
        )),
        subjects(&[entry])
    );
}

#[test]
fn an_entry_another_claim_took_is_not_removed_by_the_ack_of_the_claim_whose_hold_lapsed() {
    let mut expiry = ExpiryState::default();
    let (lapsed, taker) = (claim_id("lapsed"), claim_id("taker"));
    let entry = node_lease(NodeId::generate());
    expiry.schedule(entry.clone(), ts(10));
    claimed_by(
        &mut expiry,
        &lapsed,
        ExpiryKind::NodeLease,
        ts(10),
        batch(5),
        ts(40),
    );
    claimed_by(
        &mut expiry,
        &taker,
        ExpiryKind::NodeLease,
        ts(40),
        batch(5),
        ts(70),
    );

    expiry.ack(
        ExpiryKind::NodeLease,
        &lapsed,
        std::slice::from_ref(entry.id()),
    );

    assert_eq!(
        subjects(&claimed_by(
            &mut expiry,
            &taker,
            ExpiryKind::NodeLease,
            ts(50),
            batch(5),
            ts(80)
        )),
        subjects(std::slice::from_ref(&entry)),
        "the entry the taker holds is still its"
    );
    expiry.ack(
        ExpiryKind::NodeLease,
        &taker,
        std::slice::from_ref(entry.id()),
    );
    assert_eq!(
        claimed_by(
            &mut expiry,
            &taker,
            ExpiryKind::NodeLease,
            ts(60),
            batch(5),
            ts(90)
        ),
        Vec::new(),
        "the ack of the holder removes it"
    );
}

#[test]
fn an_entry_scheduled_for_the_instant_its_claim_holds_it_until_is_left_by_that_claims_ack_and_release()
 {
    let mut expiry = ExpiryState::default();
    let claim = claim_id("claim");
    let entry = node_lease(NodeId::generate());
    expiry.schedule(entry.clone(), ts(10));
    claimed_by(
        &mut expiry,
        &claim,
        ExpiryKind::NodeLease,
        ts(10),
        batch(5),
        ts(40),
    );
    expiry.schedule(entry.clone(), ts(40));

    expiry.ack(
        ExpiryKind::NodeLease,
        &claim,
        std::slice::from_ref(entry.id()),
    );
    expiry.release(ExpiryKind::NodeLease, &claim, ts(20));

    assert_eq!(
        claimed_by(
            &mut expiry,
            &claim_id("other"),
            ExpiryKind::NodeLease,
            ts(39),
            batch(5),
            ts(70)
        ),
        Vec::new(),
        "the release did not make the moved entry due"
    );
    assert_eq!(
        subjects(&claimed_by(
            &mut expiry,
            &claim_id("later"),
            ExpiryKind::NodeLease,
            ts(40),
            batch(5),
            ts(70)
        )),
        subjects(&[entry]),
        "the ack did not remove it"
    );
}

#[test]
fn acking_an_id_under_another_kind_removes_nothing() {
    let mut expiry = ExpiryState::default();
    let claim = claim_id("claim");
    let call_id = CallId::generate();
    let deadline = call_entry(ExpiryKind::CallDeadline, call_id);
    expiry.schedule(deadline.clone(), ts(10));

    expiry.ack(
        ExpiryKind::Dispatch,
        &claim,
        std::slice::from_ref(deadline.id()),
    );

    assert_eq!(
        subjects(&claimed(
            &mut expiry,
            ExpiryKind::CallDeadline,
            ts(10),
            batch(5),
            ts(40)
        )),
        vec![ExpirySubject::Call(call_id)]
    );
}

#[test]
fn acking_unknown_ids_or_none_changes_nothing() {
    let mut expiry = ExpiryState::default();
    let claim = claim_id("claim");
    let entry = node_lease(NodeId::generate());
    expiry.schedule(entry.clone(), ts(10));

    expiry.ack(ExpiryKind::NodeLease, &claim, &[]);
    expiry.ack(
        ExpiryKind::NodeLease,
        &claim,
        &[ExpiryId::try_from("unknown").unwrap()],
    );
    expiry.ack(
        ExpiryKind::Wait,
        &claim,
        &[ExpiryId::try_from("unknown").unwrap()],
    );

    assert_eq!(
        subjects(&claimed(
            &mut expiry,
            ExpiryKind::NodeLease,
            ts(10),
            batch(5),
            ts(40)
        )),
        subjects(&[entry])
    );
}

/// A claim by `claim_id`, hiding until `hidden_until`.
fn claimed_by(
    expiry: &mut ExpiryState,
    claim_id: &ClaimId,
    kind: ExpiryKind,
    now: Ts,
    batch: NonZeroU32,
    hidden_until: Ts,
) -> Vec<Expired> {
    let hold = Duration::from_micros(
        u64::try_from(hidden_until.unix_micros() - now.unix_micros())
            .expect("the hold is positive"),
    );
    expiry
        .claim(claim_id.clone(), kind, now, batch, hold, hidden_until)
        .expect("a new id is never reused")
}

/// A claim nobody repeats: a new id, hiding until `hidden_until`.
fn claimed(
    expiry: &mut ExpiryState,
    kind: ExpiryKind,
    now: Ts,
    batch: NonZeroU32,
    hidden_until: Ts,
) -> Vec<Expired> {
    let hold = Duration::from_micros(
        u64::try_from(hidden_until.unix_micros() - now.unix_micros())
            .expect("the hold is positive"),
    );
    expiry
        .claim(ClaimId::generate(), kind, now, batch, hold, hidden_until)
        .expect("a new id is never reused")
}

fn claim_id(text: &str) -> ClaimId {
    ClaimId::try_from(text).unwrap()
}

fn expiring_node_lease(expiry: &mut ExpiryState) -> Expired {
    let entry = node_lease(NodeId::generate());
    expiry.schedule(entry.clone(), ts(10));
    entry
}

#[test]
fn a_repeatable_claim_sent_again_returns_its_entry_and_leaves_the_hold_where_the_first_claim_put_it()
 {
    let mut expiry = ExpiryState::default();
    let entry = expiring_node_lease(&mut expiry);
    let ttl = Duration::from_micros(30);

    let first = expiry.claim(
        claim_id("a"),
        ExpiryKind::NodeLease,
        ts(10),
        batch(5),
        ttl,
        ts(40),
    );
    let again = expiry.claim(
        claim_id("a"),
        ExpiryKind::NodeLease,
        ts(20),
        batch(5),
        ttl,
        ts(50),
    );

    assert_eq!(first, Ok(vec![entry.clone()]));
    assert_eq!(again, Ok(vec![entry]));
    assert_eq!(
        claimed(&mut expiry, ExpiryKind::NodeLease, ts(39), batch(5), ts(80)),
        Vec::new()
    );
    assert_eq!(
        subjects(&claimed(
            &mut expiry,
            ExpiryKind::NodeLease,
            ts(40),
            batch(5),
            ts(80)
        ))
        .len(),
        1
    );
}

#[test]
fn a_repeatable_claim_sent_again_with_another_batch_or_ttl_is_refused_and_changes_nothing() {
    let mut expiry = ExpiryState::default();
    expiring_node_lease(&mut expiry);
    let ttl = Duration::from_micros(30);
    expiry
        .claim(
            claim_id("a"),
            ExpiryKind::NodeLease,
            ts(10),
            batch(5),
            ttl,
            ts(40),
        )
        .unwrap();

    let other_batch = expiry.claim(
        claim_id("a"),
        ExpiryKind::NodeLease,
        ts(20),
        batch(4),
        ttl,
        ts(50),
    );
    let other_ttl = expiry.claim(
        claim_id("a"),
        ExpiryKind::NodeLease,
        ts(20),
        batch(5),
        Duration::from_micros(31),
        ts(51),
    );

    assert_eq!(
        (other_batch, other_ttl),
        (Err(ClaimIdReused), Err(ClaimIdReused))
    );
    assert_eq!(
        claimed(&mut expiry, ExpiryKind::NodeLease, ts(40), batch(5), ts(70)).len(),
        1
    );
}

#[test]
fn releasing_makes_due_only_what_the_claim_still_holds() {
    let mut expiry = ExpiryState::default();
    let held = expiring_node_lease(&mut expiry);
    let ttl = Duration::from_micros(30);
    expiry
        .claim(
            claim_id("a"),
            ExpiryKind::NodeLease,
            ts(10),
            batch(5),
            ttl,
            ts(40),
        )
        .unwrap();
    let other = node_lease(NodeId::generate());
    expiry.schedule(other, ts(10));
    claimed(&mut expiry, ExpiryKind::NodeLease, ts(11), batch(5), ts(41));

    expiry.release(ExpiryKind::NodeLease, &claim_id("a"), ts(20));

    assert_eq!(
        claimed(&mut expiry, ExpiryKind::NodeLease, ts(20), batch(5), ts(60)),
        vec![held]
    );
    expiry.release(ExpiryKind::NodeLease, &claim_id("a"), ts(21));
    assert_eq!(
        claimed(&mut expiry, ExpiryKind::NodeLease, ts(21), batch(5), ts(61)),
        Vec::new()
    );
}

#[test]
fn a_replay_of_a_live_claim_returns_its_entries_and_writes_nothing() {
    let mut expiry = ExpiryState::default();
    let entry = expiring_node_lease(&mut expiry);
    let id = claim_id("reaper-1");
    let ttl = Duration::from_micros(30);
    claimed_by(
        &mut expiry,
        &id,
        ExpiryKind::NodeLease,
        ts(10),
        batch(5),
        ts(40),
    );

    let replayed = expiry.replay(&id, ExpiryKind::NodeLease, ts(20), batch(5), ttl);

    assert_eq!(replayed, Ok(Some(vec![entry])));
    assert_eq!(
        expiry.replay(&id, ExpiryKind::NodeLease, ts(39), batch(5), ttl),
        Ok(Some(vec![expiring_held(&expiry, &id)])),
        "asking does not move the hold"
    );
}

fn expiring_held(expiry: &ExpiryState, id: &ClaimId) -> Expired {
    expiry
        .indexes
        .get(&ExpiryKind::NodeLease)
        .and_then(|index| index.held_by(id).pop())
        .expect("the claim holds an entry")
}

#[test]
fn a_replay_of_a_claim_nobody_made_answers_none_and_claims_nothing() {
    let mut expiry = ExpiryState::default();
    let entry = expiring_node_lease(&mut expiry);

    let replayed = expiry.replay(
        &claim_id("reaper-1"),
        ExpiryKind::NodeLease,
        ts(20),
        batch(5),
        Duration::from_micros(30),
    );

    assert_eq!(replayed, Ok(None));
    assert_eq!(
        claimed(&mut expiry, ExpiryKind::NodeLease, ts(20), batch(5), ts(50)),
        vec![entry],
        "the entry is still due for any claim"
    );
}

#[test]
fn a_replay_of_a_claim_whose_hold_lapsed_answers_none() {
    let mut expiry = ExpiryState::default();
    expiring_node_lease(&mut expiry);
    let id = claim_id("reaper-1");
    claimed_by(
        &mut expiry,
        &id,
        ExpiryKind::NodeLease,
        ts(10),
        batch(5),
        ts(40),
    );

    let replayed = expiry.replay(
        &id,
        ExpiryKind::NodeLease,
        ts(40),
        batch(5),
        Duration::from_micros(30),
    );

    assert_eq!(replayed, Ok(None));
}

#[test]
fn a_replay_with_another_batch_or_claim_ttl_is_refused_and_a_claim_of_another_kind_is_not_it() {
    let mut expiry = ExpiryState::default();
    expiring_node_lease(&mut expiry);
    let id = claim_id("reaper-1");
    claimed_by(
        &mut expiry,
        &id,
        ExpiryKind::NodeLease,
        ts(10),
        batch(5),
        ts(40),
    );
    let ttl = Duration::from_micros(30);

    assert_eq!(
        expiry.replay(&id, ExpiryKind::NodeLease, ts(20), batch(4), ttl),
        Err(ClaimIdReused)
    );
    assert_eq!(
        expiry.replay(
            &id,
            ExpiryKind::NodeLease,
            ts(20),
            batch(5),
            Duration::from_micros(31)
        ),
        Err(ClaimIdReused)
    );
    assert_eq!(
        expiry.replay(&id, ExpiryKind::Dispatch, ts(20), batch(5), ttl),
        Ok(None)
    );
}
