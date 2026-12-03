use ostrel_backend::types::ExpirySubjectKind;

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
        expiry.claim(ExpiryKind::NodeLease, ts(9), batch(5), ts(40)),
        Vec::new()
    );
}

#[test]
fn an_entry_is_claimable_exactly_when_it_is_due() {
    let mut expiry = ExpiryState::default();
    let node_id = NodeId::generate();
    expiry.schedule(node_lease(node_id), ts(10));

    let claimed = expiry.claim(ExpiryKind::NodeLease, ts(10), batch(5), ts(40));

    assert_eq!(subjects(&claimed), vec![ExpirySubject::Node(node_id)]);
}

#[test]
fn a_claimed_entry_is_hidden_until_the_claim_ends_and_then_reappears() {
    let mut expiry = ExpiryState::default();
    let node_id = NodeId::generate();
    expiry.schedule(node_lease(node_id), ts(10));
    expiry.claim(ExpiryKind::NodeLease, ts(10), batch(5), ts(40));

    let while_hidden = expiry.claim(ExpiryKind::NodeLease, ts(39), batch(5), ts(70));
    let after_the_claim = expiry.claim(ExpiryKind::NodeLease, ts(40), batch(5), ts(70));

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

    let claimed = expiry.claim(ExpiryKind::NodeLease, ts(5), batch(2), ts(40));
    let rest = expiry.claim(ExpiryKind::NodeLease, ts(5), batch(2), ts(40));

    assert_eq!(
        subjects(&claimed),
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
        expiry.claim(ExpiryKind::NodeLease, ts(15), batch(5), ts(40)),
        Vec::new()
    );
    assert_eq!(
        expiry
            .claim(ExpiryKind::NodeLease, ts(20), batch(5), ts(40))
            .len(),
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
        subjects(&expiry.claim(ExpiryKind::NodeLease, ts(4), batch(5), ts(40))),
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
        expiry
            .claim(ExpiryKind::NodeLease, ts(10), batch(5), ts(40))
            .len(),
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
        expiry.claim(ExpiryKind::NodeLease, ts(9), batch(5), ts(40)),
        Vec::new()
    );
}

#[test]
fn a_kind_without_entries_claims_nothing() {
    let mut expiry = ExpiryState::default();
    expiry.schedule(node_lease(NodeId::generate()), ts(1));

    assert_eq!(
        expiry.claim(ExpiryKind::CallDeadline, ts(5), batch(5), ts(40)),
        Vec::new()
    );
}
