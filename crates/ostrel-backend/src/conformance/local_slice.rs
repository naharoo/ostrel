use std::time::Duration;

use ostrel_gateway_proto::identifiers::NodeId;

use super::samples::{LEASE_TTL, group, op, registration, session};
use super::{BackendFactory, ConformanceError, ConformanceFixture};
use crate::Backend;
use crate::types::{GroupInfo, RegRenewal, Registration};

fn renewal(registration: &Registration, advertised_credits: u32) -> RegRenewal {
    RegRenewal {
        reg_id: registration.reg_id,
        advertised_credits,
    }
}

pub async fn f429_members_split_each_groups_registrations_and_credits_into_those_of_the_asking_node_and_the_total<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let (first_node, second_node) = (NodeId::generate(), NodeId::generate());
    let (s1, s2, s3) = (session("s1"), session("s2"), session("s3"));
    let blue_on_first = registration(
        &s1,
        first_node,
        &group("blue"),
        std::slice::from_ref(&create),
    );
    let blue_on_second = registration(
        &s2,
        second_node,
        &group("blue"),
        std::slice::from_ref(&create),
    );
    let green_on_second = registration(
        &s3,
        second_node,
        &group("green"),
        std::slice::from_ref(&create),
    );
    for r in [&blue_on_first, &blue_on_second, &green_on_second] {
        backend.register(r.clone()).await?;
    }
    backend.renew(&s1, &[renewal(&blue_on_first, 3)]).await?;
    backend.renew(&s2, &[renewal(&blue_on_second, 4)]).await?;
    backend.renew(&s3, &[renewal(&green_on_second, 5)]).await?;

    assert_eq!(
        backend.members(&create, &first_node).await?,
        vec![
            GroupInfo {
                group: group("blue"),
                live_registrations: 2,
                advertised_credits: 7,
                running_attempts: 0,
                local_registrations: 1,
                local_credits: 3,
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
        "the asking node's slice of a group is its own registrations and their credits, the totals stay whole, and a group the node serves none of is listed with an empty slice"
    );
    assert_eq!(
        backend.members(&create, &second_node).await?,
        vec![
            GroupInfo {
                group: group("blue"),
                live_registrations: 2,
                advertised_credits: 7,
                running_attempts: 0,
                local_registrations: 1,
                local_credits: 4,
            },
            GroupInfo {
                group: group("green"),
                live_registrations: 1,
                advertised_credits: 5,
                running_attempts: 0,
                local_registrations: 1,
                local_credits: 5,
            },
        ],
        "the same Backend answers the other node with the other node's slice"
    );
    Ok(())
}

pub async fn f430_a_node_with_no_registration_of_an_op_has_an_empty_slice_in_every_group<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let other_op = op("acme.orders.v1.Orders/Cancel");
    let (serving, stranger) = (NodeId::generate(), NodeId::generate());
    let s1 = session("s1");
    let on_other_op = registration(
        &s1,
        stranger,
        &group("blue"),
        std::slice::from_ref(&other_op),
    );
    let on_create = registration(&s1, serving, &group("blue"), std::slice::from_ref(&create));
    backend.register(on_other_op.clone()).await?;
    backend.register(on_create.clone()).await?;
    backend
        .renew(&s1, &[renewal(&on_other_op, 6), renewal(&on_create, 2)])
        .await?;

    let blue = |local_registrations, local_credits| {
        vec![GroupInfo {
            group: group("blue"),
            live_registrations: 1,
            advertised_credits: 2,
            running_attempts: 0,
            local_registrations,
            local_credits,
        }]
    };
    assert_eq!(
        backend.members(&create, &stranger).await?,
        blue(0, 0),
        "a node whose registrations serve another op only has no slice of this op, whatever it advertises there"
    );
    assert_eq!(
        backend.members(&create, &NodeId::generate()).await?,
        blue(0, 0),
        "a node that registered nothing is not an error and has an empty slice"
    );
    assert_eq!(
        backend.members(&create, &serving).await?,
        blue(1, 2),
        "the node that serves the op has its slice"
    );
    Ok(())
}

pub async fn f431_a_nodes_slice_follows_the_renewal_the_rebinding_the_removal_and_the_lease_of_its_registrations<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let (first, second) = (NodeId::generate(), NodeId::generate());
    let s1 = session("s1");
    let kept = registration(&s1, first, &group("blue"), std::slice::from_ref(&create));
    let removed = registration(&s1, first, &group("blue"), std::slice::from_ref(&create));
    backend.register(kept.clone()).await?;
    backend.register(removed.clone()).await?;
    backend
        .renew(&s1, &[renewal(&kept, 3), renewal(&removed, 2)])
        .await?;
    let slice = async |node: &NodeId| -> Result<(u32, u64), ConformanceError> {
        let info = backend.members(&create, node).await?;
        Ok(info
            .first()
            .map_or((0, 0), |g| (g.local_registrations, g.local_credits)))
    };
    assert_eq!(slice(&first).await?, (2, 5), "both registrations count");

    backend.renew(&s1, &[renewal(&kept, 4)]).await?;
    assert_eq!(
        slice(&first).await?,
        (2, 6),
        "a renewal replaces the credits the slice sums"
    );

    let rebound_session = session("s2");
    let moved = Registration {
        session_id: rebound_session.clone(),
        node_id: second,
        ..kept.clone()
    };
    backend.register(moved).await?;
    assert_eq!(
        slice(&first).await?,
        (1, 2),
        "a registration that re-bound to another node leaves the slice of the first"
    );
    assert_eq!(
        slice(&second).await?,
        (1, 4),
        "and enters the slice of the second, with the credits it had advertised"
    );

    backend.deregister(&removed.reg_id).await?;
    assert_eq!(
        slice(&first).await?,
        (0, 0),
        "a removed registration leaves the slice"
    );

    let lapsing = registration(&s1, first, &group("blue"), std::slice::from_ref(&create));
    backend.register(lapsing.clone()).await?;
    backend.renew(&s1, &[renewal(&lapsing, 2)]).await?;
    assert_eq!(slice(&first).await?, (1, 2));
    fixture.clock().advance(Duration::from_secs(20))?;
    backend
        .renew(&rebound_session, &[renewal(&kept, 4)])
        .await?;
    fixture.clock().advance(Duration::from_secs(11))?;
    assert_eq!(
        slice(&first).await?,
        (0, 0),
        "a registration whose lease ended leaves the slice of its node"
    );
    assert_eq!(
        slice(&second).await?,
        (1, 4),
        "while the renewed registration of its group stays, with its credits"
    );

    fixture
        .clock()
        .advance(LEASE_TTL + Duration::from_secs(1))?;
    assert_eq!(
        backend.members(&create, &second).await?,
        Vec::new(),
        "a registration whose lease ended is in no slice and its group is gone"
    );
    Ok(())
}
