use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::RegId;
use ostrel_values::NodeId;

use super::events::next_event;
use super::samples::{
    CAPACITY, LEASE_TTL, OWNING_CLIENT, cursor, first_page, group, later, nobody, op, registration,
    session,
};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::types::{
    Channel, Deregistration, Event, GroupInfo, LeaseState, Page, Paged, RegFilter, RegRenewal,
    Registration, RegistrationInfo,
};
use crate::{Backend, BackendError};

const TWO: NonZeroU32 = NonZeroU32::MIN.saturating_add(1);
const TEN: NonZeroU32 = NonZeroU32::MIN.saturating_add(9);

fn renewal(registration: &Registration, advertised_credits: u32) -> RegRenewal {
    RegRenewal {
        reg_id: registration.reg_id,
        advertised_credits,
    }
}

pub async fn f10_register_is_idempotent_by_reg_id<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let default = group("default");
    let r = registration(
        &session("s1"),
        NodeId::generate(),
        &default,
        std::slice::from_ref(&create),
    );

    let first = backend.register(r.clone()).await?;
    let registered_again_at = fixture.clock().advance(Duration::from_secs(10))?;
    let again = backend.register(r.clone()).await?;

    assert_eq!(
        first, r.reg_id,
        "register returns the registration's reg_id"
    );
    assert_eq!(again, r.reg_id, "registering again returns the same reg_id");
    assert_eq!(
        backend.members(&create, &nobody()).await?,
        vec![GroupInfo {
            group: default,
            live_registrations: 1,
            advertised_credits: u64::from(CAPACITY),
            running_attempts: 0,
            local_registrations: 0,
            local_credits: 0,
        }],
        "one registration however often it is registered; it advertises its capacity until it renews"
    );
    assert_eq!(
        backend
            .registrations(RegFilter::default(), first_page(TEN))
            .await?,
        Paged {
            items: vec![RegistrationInfo {
                registration: r,
                advertised_credits: CAPACITY,
                expires_at: later(registered_again_at, LEASE_TTL),
            }],
            next: None,
        },
        "registering again restarts the lease"
    );
    Ok(())
}

pub async fn f11_registering_again_rebinds_the_registration_to_its_new_session_and_node<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let old_session = session("s1");
    let new_session = session("s2");
    let before = registration(
        &old_session,
        NodeId::generate(),
        &group("default"),
        std::slice::from_ref(&create),
    );
    backend.register(before.clone()).await?;
    backend.renew(&old_session, &[renewal(&before, 2)]).await?;
    let resumed = Registration {
        session_id: new_session.clone(),
        node_id: NodeId::generate(),
        ..before.clone()
    };

    backend.register(resumed.clone()).await?;

    let listed = backend
        .registrations(RegFilter::default(), first_page(TEN))
        .await?;
    assert_eq!(
        listed.items,
        vec![RegistrationInfo {
            registration: resumed.clone(),
            advertised_credits: 2,
            expires_at: later(conformance_start(), LEASE_TTL),
        }],
        "the registration is bound to its new Session and node and keeps its advertised credits"
    );
    assert_eq!(
        backend.renew(&old_session, &[renewal(&before, 1)]).await?,
        vec![LeaseState::Gone],
        "the old Session no longer holds the registration"
    );
    assert_eq!(
        backend.renew(&new_session, &[renewal(&resumed, 1)]).await?,
        vec![LeaseState::Ok {
            expires_at: later(conformance_start(), LEASE_TTL)
        }],
        "the new Session renews it"
    );
    assert_eq!(
        backend.members(&create, &nobody()).await?.len(),
        1,
        "still one group with one registration"
    );
    Ok(())
}

pub async fn f12_renew_extends_the_lease_of_live_registrations<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let s1 = session("s1");
    let node_id = NodeId::generate();
    let first = registration(
        &s1,
        node_id,
        &group("default"),
        std::slice::from_ref(&create),
    );
    let second = registration(
        &s1,
        node_id,
        &group("default"),
        std::slice::from_ref(&create),
    );
    backend.register(first.clone()).await?;
    backend.register(second.clone()).await?;
    let renewed_at = fixture.clock().advance(Duration::from_secs(20))?;
    let unknown = RegRenewal {
        reg_id: RegId::generate(),
        advertised_credits: 1,
    };

    let leases = backend
        .renew(&s1, &[renewal(&first, 1), unknown, renewal(&second, 1)])
        .await?;

    let extended = LeaseState::Ok {
        expires_at: later(renewed_at, LEASE_TTL),
    };
    assert_eq!(
        leases,
        vec![extended, LeaseState::Gone, extended],
        "one lease state per renewal, in order; an unknown registration is gone"
    );
    assert_eq!(
        backend.renew(&s1, &[]).await?,
        Vec::new(),
        "renewing nothing returns nothing"
    );

    fixture.clock().advance(Duration::from_secs(20))?;

    assert_eq!(
        backend.members(&create, &nobody()).await?,
        vec![GroupInfo {
            group: group("default"),
            live_registrations: 2,
            advertised_credits: 2,
            running_attempts: 0,
            local_registrations: 0,
            local_credits: 0,
        }],
        "renewed registrations outlive their first lease"
    );
    Ok(())
}

pub async fn f13_an_expired_registration_is_absent_from_members_without_a_sweep<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let s1 = session("s1");
    let node_id = NodeId::generate();
    let short = registration(
        &s1,
        node_id,
        &group("default"),
        std::slice::from_ref(&create),
    );
    let long = Registration {
        lease_ttl: LEASE_TTL * 2,
        sdk: None,
        ..registration(
            &s1,
            node_id,
            &group("default"),
            std::slice::from_ref(&create),
        )
    };
    backend.register(short.clone()).await?;
    backend.register(long.clone()).await?;

    fixture.clock().advance(LEASE_TTL)?;

    assert_eq!(
        backend.members(&create, &nobody()).await?,
        vec![GroupInfo {
            group: group("default"),
            live_registrations: 1,
            advertised_credits: u64::from(CAPACITY),
            running_attempts: 0,
            local_registrations: 0,
            local_credits: 0,
        }],
        "a registration whose lease ends now is no member"
    );
    let listed = backend
        .registrations(RegFilter::default(), first_page(TEN))
        .await?;
    assert_eq!(
        listed
            .items
            .iter()
            .map(|info| info.registration.reg_id)
            .collect::<Vec<_>>(),
        vec![long.reg_id],
        "an expired registration is not listed"
    );
    assert_eq!(
        backend.renew(&s1, &[renewal(&short, 1)]).await?,
        vec![LeaseState::Gone],
        "an expired registration cannot be renewed back to life"
    );

    fixture.clock().advance(LEASE_TTL)?;

    assert_eq!(
        backend.members(&create, &nobody()).await?,
        Vec::new(),
        "an op without live registrations has no groups"
    );
    Ok(())
}

pub async fn f14_deregister_removes_the_registration<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let s1 = session("s1");
    let node_id = NodeId::generate();
    let leaving = registration(
        &s1,
        node_id,
        &group("default"),
        std::slice::from_ref(&create),
    );
    let staying = registration(
        &s1,
        node_id,
        &group("default"),
        std::slice::from_ref(&create),
    );
    backend.register(leaving.clone()).await?;
    backend.register(staying.clone()).await?;

    backend.deregister(&leaving.reg_id).await?;

    assert_eq!(
        backend.members(&create, &nobody()).await?,
        vec![GroupInfo {
            group: group("default"),
            live_registrations: 1,
            advertised_credits: u64::from(CAPACITY),
            running_attempts: 0,
            local_registrations: 0,
            local_credits: 0,
        }],
        "a deregistered registration is no member"
    );
    assert_eq!(
        backend
            .registrations(RegFilter::default(), first_page(TEN))
            .await?
            .items
            .iter()
            .map(|info| info.registration.reg_id)
            .collect::<Vec<_>>(),
        vec![staying.reg_id],
        "a deregistered registration is not listed"
    );
    assert_eq!(
        backend.renew(&s1, &[renewal(&leaving, 1)]).await?,
        vec![LeaseState::Gone],
        "a deregistered registration cannot be renewed"
    );

    backend.deregister(&leaving.reg_id).await?;
    backend.deregister(&RegId::generate()).await?;

    assert_eq!(
        backend.members(&create, &nobody()).await?.len(),
        1,
        "deregistering an absent registration changes nothing"
    );
    Ok(())
}

pub async fn f411_a_deregistration_says_whether_it_removed_a_live_registration<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let s1 = session("s1");
    let node_id = NodeId::generate();
    let live = registration(
        &s1,
        node_id,
        &group("default"),
        std::slice::from_ref(&create),
    );
    let lapsing = registration(
        &s1,
        node_id,
        &group("default"),
        std::slice::from_ref(&create),
    );
    let renewed = registration(
        &s1,
        node_id,
        &group("default"),
        std::slice::from_ref(&create),
    );
    backend.register(live.clone()).await?;
    backend.register(lapsing.clone()).await?;
    backend.register(renewed.clone()).await?;

    assert_eq!(
        backend.deregister(&live.reg_id).await?,
        Deregistration::Removed,
        "the first removal of a live registration removed it"
    );
    assert_eq!(
        backend.deregister(&live.reg_id).await?,
        Deregistration::Absent,
        "the second removed nothing"
    );
    assert_eq!(
        backend.deregister(&RegId::generate()).await?,
        Deregistration::Absent,
        "a registration nobody made is absent"
    );

    fixture.clock().advance(LEASE_TTL / 2)?;
    backend
        .renew(
            &s1,
            &[RegRenewal {
                reg_id: renewed.reg_id,
                advertised_credits: 1,
            }],
        )
        .await?;
    fixture
        .clock()
        .advance(LEASE_TTL / 2 + Duration::from_micros(1))?;
    assert_eq!(
        backend.deregister(&lapsing.reg_id).await?,
        Deregistration::Absent,
        "a registration whose lease has ended is not live, so nothing live was removed"
    );
    assert_eq!(
        backend.deregister(&renewed.reg_id).await?,
        Deregistration::Removed,
        "a registration renewed before its lease ended is live past the end of its first lease"
    );
    assert_eq!(
        backend
            .registrations(RegFilter::default(), first_page(TEN))
            .await?
            .items
            .len(),
        0,
        "and nothing is listed"
    );
    Ok(())
}

pub async fn f15_membership_changes_are_published_on_the_membership_channel<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let cancel = op("acme.orders.v1.Orders/Cancel");
    let refund = op("acme.billing.v1.Billing/Refund");
    let s1 = session("s1");
    let node_id = NodeId::generate();
    let orders = registration(
        &s1,
        node_id,
        &group("default"),
        &[create.clone(), cancel.clone()],
    );
    let billing = registration(
        &s1,
        node_id,
        &group("default"),
        std::slice::from_ref(&refund),
    );
    let mut events = backend.subscribe(&[Channel::Membership]).await?;
    let changed = |op| Event::MembershipChanged { op };

    backend.register(orders.clone()).await?;
    let registered = [
        next_event(&mut events).await?,
        next_event(&mut events).await?,
    ];
    backend.deregister(&orders.reg_id).await?;
    let deregistered = [
        next_event(&mut events).await?,
        next_event(&mut events).await?,
    ];
    backend.deregister(&orders.reg_id).await?;
    backend.register(billing).await?;
    let after_absent_deregister = next_event(&mut events).await?;

    for published in [&registered, &deregistered] {
        assert!(
            published.contains(&changed(create.clone()))
                && published.contains(&changed(cancel.clone())),
            "registering and deregistering publish a change for each op: {published:?}"
        );
    }
    assert_eq!(
        after_absent_deregister,
        changed(refund),
        "deregistering an absent registration publishes nothing"
    );
    Ok(())
}

pub async fn f16_advertised_credits_are_reflected_in_members_and_registrations<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let s1 = session("s1");
    let s2 = session("s2");
    let node_id = NodeId::generate();
    let blue_1 = registration(&s1, node_id, &group("blue"), std::slice::from_ref(&create));
    let blue_2 = registration(&s2, node_id, &group("blue"), std::slice::from_ref(&create));
    let green = registration(&s2, node_id, &group("green"), std::slice::from_ref(&create));
    for r in [&blue_1, &blue_2, &green] {
        backend.register(r.clone()).await?;
    }

    backend.renew(&s1, &[renewal(&blue_1, 3)]).await?;
    backend
        .renew(&s2, &[renewal(&blue_2, 4), renewal(&green, 5)])
        .await?;

    assert_eq!(
        backend.members(&create, &nobody()).await?,
        vec![
            GroupInfo {
                group: group("blue"),
                live_registrations: 2,
                advertised_credits: 7,
                running_attempts: 0,
                local_registrations: 0,
                local_credits: 0,
            },
            GroupInfo {
                group: group("green"),
                live_registrations: 1,
                advertised_credits: 5,
                running_attempts: 0,
                local_registrations: 0,
                local_credits: 0,
            },
        ],
        "each group sums its registrations' last advertised credits, groups in name order"
    );

    backend.renew(&s1, &[renewal(&blue_1, 0)]).await?;

    assert_eq!(
        backend
            .members(&create, &nobody())
            .await?
            .first()
            .map(|blue| blue.advertised_credits),
        Some(4),
        "a renewal replaces the registration's credits rather than adding to them"
    );
    let listed = backend
        .registrations(RegFilter::default(), first_page(TEN))
        .await?;
    let credits = listed
        .items
        .iter()
        .find(|info| info.registration.reg_id == blue_1.reg_id)
        .map(|info| info.advertised_credits);
    assert_eq!(
        credits,
        Some(0),
        "the listing shows a registration's last advertised credits"
    );
    Ok(())
}

pub async fn f110_registering_a_live_reg_id_with_another_group_or_ops_is_a_conflict<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let cancel = op("acme.orders.v1.Orders/Cancel");
    let original = registration(
        &session("s1"),
        NodeId::generate(),
        &group("default"),
        std::slice::from_ref(&create),
    );
    backend.register(original.clone()).await?;
    let other_group = Registration {
        group: group("canary"),
        ..original.clone()
    };
    let other_ops = Registration {
        ops: vec![create.clone(), cancel],
        ..original.clone()
    };

    let regrouped = backend.register(other_group.clone()).await;
    let reopped = backend.register(other_ops).await;

    assert!(
        matches!(regrouped, Err(BackendError::Conflict { .. })),
        "a live registration cannot move to another group: {regrouped:?}"
    );
    assert!(
        matches!(reopped, Err(BackendError::Conflict { .. })),
        "a live registration cannot change its ops: {reopped:?}"
    );
    let listed = backend
        .registrations(RegFilter::default(), first_page(TEN))
        .await?;
    assert_eq!(
        listed
            .items
            .iter()
            .map(|info| info.registration.clone())
            .collect::<Vec<_>>(),
        vec![original],
        "a conflicting registration changes nothing"
    );

    fixture.clock().advance(LEASE_TTL)?;
    backend.register(other_group.clone()).await?;

    assert_eq!(
        backend
            .members(&create, &nobody())
            .await?
            .first()
            .map(|info| info.group.clone()),
        Some(group("canary")),
        "once the lease has expired the reg_id is free for any definition"
    );
    Ok(())
}

pub async fn f112_registrations_lists_live_registrations_by_filter_in_pages<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let cancel = op("acme.orders.v1.Orders/Cancel");
    let s1 = session("s1");
    let node_id = NodeId::generate();
    let a = registration(&s1, node_id, &group("blue"), std::slice::from_ref(&create));
    let b = registration(
        &s1,
        node_id,
        &group("green"),
        &[create.clone(), cancel.clone()],
    );
    let c = registration(&s1, node_id, &group("blue"), std::slice::from_ref(&cancel));
    for r in [&a, &b, &c] {
        backend.register(r.clone()).await?;
    }
    let reg_ids = |page: &Paged<RegistrationInfo>| {
        page.items
            .iter()
            .map(|info| info.registration.reg_id)
            .collect::<Vec<_>>()
    };
    let listing = |op, group| RegFilter {
        op,
        group,
        node: None,
    };

    let by_op = backend
        .registrations(listing(Some(create.clone()), None), first_page(TEN))
        .await?;
    let by_group = backend
        .registrations(listing(None, Some(group("blue"))), first_page(TEN))
        .await?;
    let by_both = backend
        .registrations(
            listing(Some(cancel.clone()), Some(group("blue"))),
            first_page(TEN),
        )
        .await?;

    assert_eq!(
        reg_ids(&by_op),
        vec![a.reg_id, b.reg_id],
        "registrations serving the op, by reg_id"
    );
    assert_eq!(
        reg_ids(&by_group),
        vec![a.reg_id, c.reg_id],
        "registrations of the group, by reg_id"
    );
    assert_eq!(
        reg_ids(&by_both),
        vec![c.reg_id],
        "both filters apply together"
    );
    assert_eq!(
        by_op.next, None,
        "a listing that fits one page has no next page"
    );

    let page_1 = backend
        .registrations(RegFilter::default(), first_page(TWO))
        .await?;
    let page_2 = backend
        .registrations(
            RegFilter::default(),
            Page {
                after: page_1.next.clone(),
                limit: TWO,
            },
        )
        .await?;

    assert_eq!(
        reg_ids(&page_1),
        vec![a.reg_id, b.reg_id],
        "the first page holds `limit` items"
    );
    assert!(
        page_1.next.is_some(),
        "a full page with more items after it has a next page"
    );
    assert_eq!(
        reg_ids(&page_2),
        vec![c.reg_id],
        "the next page continues after the cursor"
    );
    assert_eq!(page_2.next, None, "the last page has no next page");

    let foreign = Page {
        after: Some(cursor("not-a-cursor")),
        limit: TWO,
    };
    let rejected = backend.registrations(RegFilter::default(), foreign).await;

    assert!(
        matches!(rejected, Err(BackendError::Invalid { .. })),
        "a cursor the Backend did not hand out is invalid: {rejected:?}"
    );

    an_op_listing_pages_through_a_deregistration(backend, &a, &b).await
}

/// Seven registrations like `both`, which serves two ops, join `only` and `both` in listing the op they share; that
/// listing is paged two at a time, and the first registration of the third page is deregistered before it is read.
async fn an_op_listing_pages_through_a_deregistration<B: Backend>(
    backend: &FaultyBackend<B>,
    only: &Registration,
    both: &Registration,
) -> Result<(), ConformanceError> {
    let shared = only.ops.first().cloned().ok_or(ConformanceError::Setup {
        what: "a registration serves an op",
    })?;
    let mut serving_create: Vec<RegId> = vec![only.reg_id, both.reg_id];
    for _ in 0..7 {
        let another = registration(&both.session_id, both.node_id, &group("pages"), &both.ops);
        backend.register(another.clone()).await?;
        serving_create.push(another.reg_id);
    }
    serving_create.sort();
    let mut remaining = serving_create;
    let mut after = None;
    for round in 1..=4 {
        let page = backend
            .registrations(
                RegFilter {
                    op: Some(shared.clone()),
                    group: None,
                    node: None,
                },
                Page { after, limit: TWO },
            )
            .await?;
        let wanted: Vec<RegId> = remaining.iter().take(2).copied().collect();
        let listed: Vec<RegId> = page
            .items
            .iter()
            .map(|info| info.registration.reg_id)
            .collect();
        assert_eq!(
            listed, wanted,
            "page {round} of the op's listing holds the next `limit` registrations, by reg_id"
        );
        remaining.drain(..wanted.len());
        assert_eq!(
            page.next.is_some(),
            !remaining.is_empty(),
            "a page has a next page exactly when registrations follow it (page {round})"
        );
        after = page.next;
        if round == 2 {
            let leaving = remaining.remove(0);
            backend.deregister(&leaving).await?;
        }
    }
    Ok(())
}

pub async fn f113_register_rejects_a_registration_without_ops_or_with_a_repeated_op<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let template = registration(
        &session("s1"),
        NodeId::generate(),
        &group("default"),
        std::slice::from_ref(&create),
    );

    let without_ops = backend
        .register(Registration {
            ops: Vec::new(),
            ..template.clone()
        })
        .await;
    let repeated = backend
        .register(Registration {
            ops: vec![create.clone(), create.clone()],
            ..template
        })
        .await;

    assert!(
        matches!(without_ops, Err(BackendError::Invalid { .. })),
        "a registration must serve at least one op: {without_ops:?}"
    );
    assert!(
        matches!(repeated, Err(BackendError::Invalid { .. })),
        "a registration lists each op once: {repeated:?}"
    );
    assert_eq!(
        backend.members(&create, &nobody()).await?,
        Vec::new(),
        "a rejected registration stores nothing"
    );
    Ok(())
}

pub async fn f137_a_registration_records_its_owning_client_and_only_that_client_may_rebind_it<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let original = registration(
        &session("s1"),
        NodeId::generate(),
        &group("default"),
        std::slice::from_ref(&create),
    );
    backend.register(original.clone()).await?;

    let listed = backend
        .registrations(RegFilter::default(), first_page(TEN))
        .await?;
    assert_eq!(
        listed
            .items
            .iter()
            .map(|info| info.registration.client_id.as_str())
            .collect::<Vec<_>>(),
        vec![OWNING_CLIENT],
        "a registration is listed with the client that owns it"
    );

    let resumed = Registration {
        session_id: session("s2"),
        node_id: NodeId::generate(),
        ..original.clone()
    };
    assert_eq!(
        backend.register(resumed.clone()).await?,
        original.reg_id,
        "the owning client re-binds its registration to a new Session and node"
    );
    let listed = backend
        .registrations(RegFilter::default(), first_page(TEN))
        .await?;
    assert_eq!(
        listed
            .items
            .iter()
            .map(|info| info.registration.clone())
            .collect::<Vec<_>>(),
        vec![resumed.clone()],
        "the re-bound registration keeps its owner"
    );

    let taken = backend
        .register(Registration {
            client_id: "client-b".to_owned(),
            session_id: session("s3"),
            ..resumed.clone()
        })
        .await;
    assert!(
        matches!(
            &taken,
            Err(BackendError::Conflict { detail })
                if *detail == format!("registration {} belongs to another client", resumed.reg_id)
        ),
        "another client cannot take over a live registration by naming its reg_id: {taken:?}"
    );
    let listed = backend
        .registrations(RegFilter::default(), first_page(TEN))
        .await?;
    assert_eq!(
        listed
            .items
            .iter()
            .map(|info| info.registration.clone())
            .collect::<Vec<_>>(),
        vec![resumed.clone()],
        "the refused takeover changed nothing"
    );

    let anonymous_id = RegId::generate();
    let anonymous = backend
        .register(Registration {
            reg_id: anonymous_id,
            client_id: String::new(),
            ..resumed
        })
        .await;
    assert!(
        matches!(
            &anonymous,
            Err(BackendError::Invalid { detail })
                if *detail == format!("registration {anonymous_id} has no owning client")
        ),
        "a registration without an owning client is invalid: {anonymous:?}"
    );
    assert_eq!(
        backend.members(&create, &nobody()).await?.len(),
        1,
        "a rejected registration stores nothing"
    );
    Ok(())
}

pub async fn f372_a_registrations_listing_filtered_by_node_lists_that_nodes_registrations_only<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let (first_node, second_node) = (NodeId::generate(), NodeId::generate());
    let on_first = registration(
        &session("s1"),
        first_node,
        &group("default"),
        std::slice::from_ref(&create),
    );
    let on_second = registration(
        &session("s2"),
        second_node,
        &group("default"),
        std::slice::from_ref(&create),
    );
    backend.register(on_first.clone()).await?;
    backend.register(on_second.clone()).await?;

    let reg_ids_on = |node: Option<NodeId>| {
        let backend = &backend;
        async move {
            backend
                .registrations(
                    RegFilter {
                        node,
                        ..RegFilter::default()
                    },
                    first_page(TEN),
                )
                .await
                .map(|listed| {
                    let mut ids: Vec<_> = listed
                        .items
                        .iter()
                        .map(|info| info.registration.reg_id)
                        .collect();
                    ids.sort();
                    ids
                })
        }
    };

    assert_eq!(
        reg_ids_on(Some(first_node)).await?,
        vec![on_first.reg_id],
        "a node's filter lists its own registration only"
    );
    assert_eq!(
        reg_ids_on(Some(second_node)).await?,
        vec![on_second.reg_id],
        "the other node's filter lists the other registration only"
    );
    assert_eq!(
        reg_ids_on(Some(NodeId::generate())).await?,
        Vec::<RegId>::new(),
        "a node without registrations lists none"
    );
    let mut both = vec![on_first.reg_id, on_second.reg_id];
    both.sort();
    assert_eq!(
        reg_ids_on(None).await?,
        both,
        "no node filter lists every registration"
    );
    Ok(())
}

pub async fn f373_a_registration_keeps_the_sdk_its_session_declared<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let declared = Registration {
        sdk: Some("ostrel-rust/1.4.2".to_owned()),
        ..registration(
            &session("s1"),
            NodeId::generate(),
            &group("default"),
            std::slice::from_ref(&create),
        )
    };
    let undeclared = registration(
        &session("s2"),
        NodeId::generate(),
        &group("canary"),
        std::slice::from_ref(&create),
    );
    backend.register(declared.clone()).await?;
    backend.register(undeclared.clone()).await?;

    let listed = backend
        .registrations(RegFilter::default(), first_page(TEN))
        .await?;
    let sdk_of = |reg_id: RegId| {
        listed
            .items
            .iter()
            .find(|info| info.registration.reg_id == reg_id)
            .map(|info| info.registration.sdk.clone())
    };
    assert_eq!(
        sdk_of(declared.reg_id),
        Some(Some("ostrel-rust/1.4.2".to_owned())),
        "the listing shows the SDK a Session declared"
    );
    assert_eq!(
        sdk_of(undeclared.reg_id),
        Some(None),
        "a Session that declared none leaves none"
    );
    Ok(())
}
