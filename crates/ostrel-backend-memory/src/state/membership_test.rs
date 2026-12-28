use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_values::NodeId;

use super::*;

const TTL: Duration = Duration::from_micros(100);

fn ts(unix_micros: i64) -> Ts {
    Ts::try_from(unix_micros).unwrap()
}

fn op(text: &str) -> OpId {
    text.parse().unwrap()
}

fn group(text: &str) -> GroupName {
    text.parse().unwrap()
}

fn session(text: &str) -> SessionId {
    SessionId::try_from(text).unwrap()
}

fn create() -> OpId {
    op("acme.orders.v1.Orders/Create")
}

fn registration(session_text: &str, group_text: &str, ops: &[OpId]) -> Registration {
    Registration {
        reg_id: RegId::generate(),
        client_id: "client-a".to_owned(),
        session_id: session(session_text),
        node_id: NodeId::generate(),
        group: group(group_text),
        ops: ops.to_vec(),
        capacity: 3,
        labels: BTreeMap::new(),
        lease_ttl: TTL,
        sdk: None,
    }
}

fn renewal(r: &Registration, advertised_credits: u32) -> RegRenewal {
    RegRenewal {
        reg_id: r.reg_id,
        advertised_credits,
    }
}

fn all(limit: u32) -> Page {
    Page {
        after: None,
        limit: NonZeroU32::new(limit).unwrap(),
    }
}

fn listed(membership: &MembershipState, now: Ts) -> Vec<RegistrationInfo> {
    membership
        .registrations(&RegFilter::default(), &all(100), now)
        .unwrap()
        .items
}

#[test]
fn live_registrations_count_for_each_op_they_serve_with_the_credits_they_last_advertised() {
    let mut membership = MembershipState::default();
    let (create, ship) = (create(), op("acme.orders.v1.Orders/Ship"));
    let both = registration("s1", "blue", &[create.clone(), ship.clone()]);
    let twin = registration("s2", "blue", std::slice::from_ref(&create));
    let lapsing = registration("s3", "green", std::slice::from_ref(&create));
    membership.register(both.clone(), ts(0)).unwrap();
    membership.register(twin.clone(), ts(0)).unwrap();
    membership.register(lapsing, ts(0)).unwrap();
    membership
        .renew(&session("s1"), &[renewal(&both, 1)], ts(50))
        .unwrap();
    membership
        .renew(&session("s2"), &[renewal(&twin, 3)], ts(50))
        .unwrap();

    let (registrations, credits) = membership.live_counts(ts(100));

    assert_eq!(
        registrations,
        BTreeMap::from([
            ((create.clone(), group("blue")), 2),
            ((ship.clone(), group("blue")), 1),
        ]),
        "a registration whose lease ended at 100 is not counted"
    );
    assert_eq!(
        credits,
        BTreeMap::from([((create, group("blue")), 4), ((ship, group("blue")), 1)])
    );
}

#[test]
fn a_new_registration_advertises_its_capacity_and_leases_for_its_ttl() {
    let mut membership = MembershipState::default();
    let r = registration("s1", "default", &[create()]);

    membership.register(r.clone(), ts(10)).unwrap();

    assert_eq!(
        listed(&membership, ts(10)),
        vec![RegistrationInfo {
            registration: r,
            advertised_credits: 3,
            expires_at: ts(110),
        }]
    );
}

#[test]
fn a_registration_without_ops_is_rejected() {
    let mut membership = MembershipState::default();
    let r = registration("s1", "default", &[]);

    assert_eq!(
        membership.register(r.clone(), ts(10)),
        Err(MembershipError::NoOps { reg_id: r.reg_id })
    );
    assert_eq!(listed(&membership, ts(10)), Vec::new());
}

#[test]
fn a_registration_listing_an_op_twice_is_rejected_naming_it() {
    let mut membership = MembershipState::default();
    let cancel = op("acme.orders.v1.Orders/Cancel");
    let r = registration("s1", "default", &[create(), cancel.clone(), cancel.clone()]);

    assert_eq!(
        membership.register(r.clone(), ts(10)),
        Err(MembershipError::RepeatedOp {
            reg_id: r.reg_id,
            op: cancel
        })
    );
}

#[test]
fn a_registration_with_an_unrepresentable_ttl_is_rejected() {
    let mut membership = MembershipState::default();
    let r = Registration {
        lease_ttl: Duration::ZERO,
        sdk: None,
        ..registration("s1", "default", &[create()])
    };

    assert_eq!(
        membership.register(r, ts(10)),
        Err(MembershipError::Ttl(TtlError::Zero))
    );
}

#[test]
fn registering_a_live_registration_again_rebinds_it_and_keeps_its_credits() {
    let mut membership = MembershipState::default();
    let r = registration("s1", "default", &[create()]);
    membership.register(r.clone(), ts(10)).unwrap();
    membership
        .renew(&session("s1"), &[renewal(&r, 1)], ts(20))
        .unwrap();
    let resumed = Registration {
        session_id: session("s2"),
        node_id: NodeId::generate(),
        capacity: 8,
        ..r
    };

    membership.register(resumed.clone(), ts(50)).unwrap();

    assert_eq!(
        listed(&membership, ts(50)),
        vec![RegistrationInfo {
            registration: resumed,
            advertised_credits: 1,
            expires_at: ts(150),
        }]
    );
}

#[test]
fn registering_a_live_registration_with_another_group_or_ops_is_a_conflict() {
    let mut membership = MembershipState::default();
    let r = registration("s1", "default", &[create()]);
    membership.register(r.clone(), ts(10)).unwrap();
    let regrouped = Registration {
        group: group("canary"),
        ..r.clone()
    };
    let reopped = Registration {
        ops: vec![create(), op("acme.orders.v1.Orders/Cancel")],
        ..r.clone()
    };

    assert_eq!(
        membership.register(regrouped, ts(20)),
        Err(MembershipError::Redefined { reg_id: r.reg_id })
    );
    assert_eq!(
        membership.register(reopped, ts(20)),
        Err(MembershipError::Redefined { reg_id: r.reg_id })
    );
    assert_eq!(listed(&membership, ts(20))[0].registration, r);
}

#[test]
fn registering_a_live_registration_as_another_client_is_a_conflict_and_changes_nothing() {
    let mut membership = MembershipState::default();
    let r = registration("s1", "default", &[create()]);
    membership.register(r.clone(), ts(10)).unwrap();
    let taken = Registration {
        client_id: "client-b".to_owned(),
        session_id: session("s2"),
        ..r.clone()
    };

    assert_eq!(
        membership.register(taken, ts(20)),
        Err(MembershipError::OtherOwner { reg_id: r.reg_id })
    );
    assert_eq!(listed(&membership, ts(20))[0].registration, r);
}

#[test]
fn a_registration_without_an_owning_client_is_rejected() {
    let mut membership = MembershipState::default();
    let r = Registration {
        client_id: String::new(),
        ..registration("s1", "default", &[create()])
    };

    assert_eq!(
        membership.register(r.clone(), ts(10)),
        Err(MembershipError::NoOwner { reg_id: r.reg_id })
    );
    assert_eq!(listed(&membership, ts(10)), Vec::new());
}

#[test]
fn an_expired_registration_may_be_taken_by_another_client() {
    let mut membership = MembershipState::default();
    let r = registration("s1", "default", &[create()]);
    membership.register(r.clone(), ts(10)).unwrap();
    let taken = Registration {
        client_id: "client-b".to_owned(),
        ..r
    };

    membership.register(taken.clone(), ts(110)).unwrap();

    assert_eq!(listed(&membership, ts(110))[0].registration, taken);
}

#[test]
fn an_expired_registration_is_replaced_as_new() {
    let mut membership = MembershipState::default();
    let r = registration("s1", "default", &[create()]);
    membership.register(r.clone(), ts(10)).unwrap();
    membership
        .renew(&session("s1"), &[renewal(&r, 1)], ts(20))
        .unwrap();
    let regrouped = Registration {
        group: group("canary"),
        ..r
    };

    membership.register(regrouped.clone(), ts(120)).unwrap();

    assert_eq!(
        listed(&membership, ts(120)),
        vec![RegistrationInfo {
            registration: regrouped,
            advertised_credits: 3,
            expires_at: ts(220),
        }]
    );
}

#[test]
fn renewing_extends_the_lease_from_now_and_replaces_the_credits() {
    let mut membership = MembershipState::default();
    let r = registration("s1", "default", &[create()]);
    membership.register(r.clone(), ts(10)).unwrap();

    let leases = membership
        .renew(&session("s1"), &[renewal(&r, 2)], ts(60))
        .unwrap();

    assert_eq!(
        leases,
        vec![LeaseState::Ok {
            expires_at: ts(160)
        }]
    );
    assert_eq!(listed(&membership, ts(150))[0].advertised_credits, 2);
}

#[test]
fn renewing_from_another_session_an_expired_or_an_unknown_registration_is_gone() {
    let mut membership = MembershipState::default();
    let held = registration("s1", "default", &[create()]);
    let expired = Registration {
        lease_ttl: Duration::from_micros(5),
        sdk: None,
        ..registration("s1", "default", &[create()])
    };
    let other_session = registration("s2", "default", &[create()]);
    for r in [&held, &expired, &other_session] {
        membership.register(r.clone(), ts(10)).unwrap();
    }
    let unknown = registration("s1", "default", &[create()]);

    let leases = membership
        .renew(
            &session("s1"),
            &[
                renewal(&held, 1),
                renewal(&expired, 1),
                renewal(&other_session, 1),
                renewal(&unknown, 1),
            ],
            ts(15),
        )
        .unwrap();

    assert_eq!(
        leases,
        vec![
            LeaseState::Ok {
                expires_at: ts(115)
            },
            LeaseState::Gone,
            LeaseState::Gone,
            LeaseState::Gone,
        ]
    );
}

#[test]
fn renewing_a_lease_past_the_backend_time_range_fails() {
    let mut membership = MembershipState::default();
    let r = registration("s1", "default", &[create()]);
    membership.register(r.clone(), ts(i64::MAX - 150)).unwrap();

    let error = membership
        .renew(&session("s1"), &[renewal(&r, 1)], ts(i64::MAX - 60))
        .unwrap_err();

    assert_eq!(
        error,
        MembershipError::Ttl(TtlError::OutOfRange {
            from: ts(i64::MAX - 60),
            ttl: TTL
        })
    );
}

#[test]
fn deregistering_a_live_registration_returns_its_ops() {
    let mut membership = MembershipState::default();
    let r = registration("s1", "default", &[create()]);
    membership.register(r.clone(), ts(10)).unwrap();

    assert_eq!(
        membership.deregister(&r.reg_id, ts(20)),
        Some(vec![create()])
    );
    assert_eq!(listed(&membership, ts(20)), Vec::new());
}

#[test]
fn deregistering_an_expired_or_unknown_registration_returns_nothing() {
    let mut membership = MembershipState::default();
    let r = registration("s1", "default", &[create()]);
    membership.register(r.clone(), ts(10)).unwrap();

    assert_eq!(membership.deregister(&r.reg_id, ts(110)), None);
    assert_eq!(membership.deregister(&RegId::generate(), ts(110)), None);
}

#[test]
fn members_sum_live_registrations_and_credits_per_group_by_group_name() {
    let mut membership = MembershipState::default();
    let blue_1 = registration("s1", "blue", &[create()]);
    let blue_2 = registration("s1", "blue", &[create()]);
    let green = registration("s1", "green", &[create()]);
    let other_op = registration("s1", "red", &[op("acme.orders.v1.Orders/Cancel")]);
    for r in [&green, &blue_1, &blue_2, &other_op] {
        membership.register(r.clone(), ts(10)).unwrap();
    }
    membership
        .renew(
            &session("s1"),
            &[renewal(&blue_1, 1), renewal(&blue_2, 2)],
            ts(10),
        )
        .unwrap();

    assert_eq!(
        membership.members(&create(), &NodeId::generate(), ts(10)),
        vec![
            GroupInfo {
                group: group("blue"),
                live_registrations: 2,
                advertised_credits: 3,
                running_attempts: 0,
                local_registrations: 0,
                local_credits: 0,
            },
            GroupInfo {
                group: group("green"),
                live_registrations: 1,
                advertised_credits: 3,
                running_attempts: 0,
                local_registrations: 0,
                local_credits: 0,
            },
        ]
    );
}

#[test]
fn members_leave_out_registrations_whose_lease_ends_now() {
    let mut membership = MembershipState::default();
    membership
        .register(registration("s1", "blue", &[create()]), ts(10))
        .unwrap();

    assert_eq!(
        membership
            .members(&create(), &NodeId::generate(), ts(109))
            .len(),
        1
    );
    assert_eq!(
        membership.members(&create(), &NodeId::generate(), ts(110)),
        Vec::new()
    );
}

#[test]
fn registrations_filter_by_op_and_group() {
    let mut membership = MembershipState::default();
    let cancel = op("acme.orders.v1.Orders/Cancel");
    let a = registration("s1", "blue", &[create()]);
    let b = registration("s1", "green", &[create(), cancel.clone()]);
    for r in [&a, &b] {
        membership.register(r.clone(), ts(10)).unwrap();
    }
    let filter = RegFilter {
        op: Some(cancel),
        group: Some(group("green")),
        node: None,
    };

    let page = membership.registrations(&filter, &all(10), ts(10)).unwrap();

    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].registration, b);
}

#[test]
fn registrations_page_after_the_reg_id_in_the_cursor() {
    let mut membership = MembershipState::default();
    let first = registration("s1", "blue", &[create()]);
    let second = registration("s1", "blue", &[create()]);
    let third = registration("s1", "blue", &[create()]);
    for r in [&third, &first, &second] {
        membership.register(r.clone(), ts(10)).unwrap();
    }

    let page_1 = membership
        .registrations(&RegFilter::default(), &all(2), ts(10))
        .unwrap();
    let page_2 = membership
        .registrations(
            &RegFilter::default(),
            &Page {
                after: page_1.next.clone(),
                limit: NonZeroU32::new(2).unwrap(),
            },
            ts(10),
        )
        .unwrap();

    assert_eq!(
        page_1.next.as_ref().map(Cursor::as_str),
        Some(second.reg_id.to_string().as_str())
    );
    assert_eq!(page_2.items.len(), 1);
    assert_eq!(page_2.items[0].registration, third);
    assert_eq!(page_2.next, None);
}

#[test]
fn a_page_that_ends_exactly_at_the_last_registration_has_no_next_page() {
    let mut membership = MembershipState::default();
    membership
        .register(registration("s1", "blue", &[create()]), ts(10))
        .unwrap();

    let page = membership
        .registrations(&RegFilter::default(), &all(1), ts(10))
        .unwrap();

    assert_eq!(page.items.len(), 1);
    assert_eq!(page.next, None);
}

#[test]
fn a_cursor_that_is_not_a_reg_id_is_foreign() {
    let membership = MembershipState::default();
    let cursor = Cursor::try_from("not-a-cursor").unwrap();

    let error = membership
        .registrations(
            &RegFilter::default(),
            &Page {
                after: Some(cursor.clone()),
                limit: NonZeroU32::MIN,
            },
            ts(10),
        )
        .unwrap_err();

    assert_eq!(error, MembershipError::ForeignCursor { cursor });
}

#[test]
fn a_redefinition_is_a_conflict_and_other_rejections_are_invalid_arguments() {
    let reg_id = RegId::generate();

    let conflict = BackendError::from(MembershipError::Redefined { reg_id });
    let taken = BackendError::from(MembershipError::OtherOwner { reg_id });
    let invalid = [
        MembershipError::NoOps { reg_id },
        MembershipError::NoOwner { reg_id },
        MembershipError::RepeatedOp {
            reg_id,
            op: create(),
        },
        MembershipError::ForeignCursor {
            cursor: Cursor::try_from("x").unwrap(),
        },
        MembershipError::Ttl(TtlError::Zero),
    ];

    assert!(
        matches!(&conflict, BackendError::Conflict { detail } if *detail == format!("registration {reg_id} is live with another group or other ops")),
        "{conflict:?}"
    );
    assert!(
        matches!(&taken, BackendError::Conflict { detail } if *detail == format!("registration {reg_id} belongs to another client")),
        "{taken:?}"
    );
    for error in invalid {
        let detail = error.to_string();
        let mapped = BackendError::from(error);
        assert!(
            matches!(&mapped, BackendError::Invalid { detail: mapped_detail } if *mapped_detail == detail),
            "{mapped:?}"
        );
    }
}

#[test]
fn a_live_registration_is_held_by_the_session_it_is_bound_to() {
    let mut membership = MembershipState::default();
    let r = registration("s1", "default", &[create()]);
    membership.register(r.clone(), ts(0)).unwrap();

    assert_eq!(membership.held(&r.reg_id, &session("s1"), ts(99)), Some(&r));
}

#[test]
fn a_registration_is_not_held_by_another_session_after_its_lease_or_when_unknown() {
    let mut membership = MembershipState::default();
    let r = registration("s1", "default", &[create()]);
    membership.register(r.clone(), ts(0)).unwrap();

    assert_eq!(membership.held(&r.reg_id, &session("s2"), ts(1)), None);
    assert_eq!(membership.held(&r.reg_id, &session("s1"), ts(100)), None);
    assert_eq!(
        membership.held(&RegId::generate(), &session("s1"), ts(1)),
        None
    );
}

fn batch(size: u32) -> NonZeroU32 {
    NonZeroU32::new(size).unwrap()
}

#[test]
fn a_sweep_removes_the_registrations_whose_lease_ended_and_returns_them() {
    let mut membership = MembershipState::default();
    let ended = registration("s1", "default", &[create()]);
    let live = registration("s2", "default", &[create()]);
    membership.register(ended.clone(), ts(0)).unwrap();
    membership.register(live.clone(), ts(1)).unwrap();

    let swept = membership.sweep(ts(100), batch(10));

    assert_eq!(swept, vec![ended.clone()]);
    assert_eq!(
        membership.registrations.keys().collect::<Vec<_>>(),
        vec![&live.reg_id]
    );
    assert_eq!(membership.deregister(&ended.reg_id, ts(100)), None);
}

#[test]
fn a_registration_sweep_removes_at_most_its_batch() {
    let mut membership = MembershipState::default();
    membership
        .register(registration("s1", "default", &[create()]), ts(0))
        .unwrap();
    membership
        .register(registration("s2", "default", &[create()]), ts(0))
        .unwrap();

    assert_eq!(membership.sweep(ts(100), batch(1)).len(), 1);
    assert_eq!(membership.sweep(ts(100), batch(1)).len(), 1);
    assert_eq!(membership.sweep(ts(100), batch(1)), Vec::new());
}

#[test]
fn settling_a_claim_lowers_what_it_counted_once_and_never_raises_it() {
    let mut membership = MembershipState::default();
    let r = registration("s1", "default", &[create()]);
    membership.register(r.clone(), ts(0)).unwrap();
    membership
        .renew(&session("s1"), &[renewal(&r, 5)], ts(10))
        .unwrap();
    let claim = ClaimId::try_from("claim-1").unwrap();
    membership.spend(&r.reg_id, &claim, 4);

    membership.settle(&r.reg_id, &claim, 1);
    assert_eq!(membership.free_credits_of(&r.reg_id, ts(20)), 4);
    membership.settle(&r.reg_id, &claim, 1);
    assert_eq!(membership.free_credits_of(&r.reg_id, ts(20)), 4);
    membership.settle(&r.reg_id, &claim, 3);
    assert_eq!(membership.free_credits_of(&r.reg_id, ts(20)), 4);
}
