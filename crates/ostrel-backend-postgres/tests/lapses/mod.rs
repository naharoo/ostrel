//! What a registration's lease decides: who may take over its id, whose renewal counts and what a renewal gives
//! back, against a real server.

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::time::Duration;

use crate::contention::rig;
use crate::support::administer;
use ostrel_backend::types::{LeaseState, Page, RegFilter, RegRenewal, Registration, SessionId};
use ostrel_backend::{Backend, BoxError};
use ostrel_gateway_proto::identifiers::{GroupName, OpId, RegId};
use ostrel_values::{NodeId, Ts};

const LEASE: Duration = Duration::from_secs(15);
const START: i64 = 1_700_000_000_000_000;

fn registration(
    client: &str,
    session: &str,
    group: &str,
    op: &str,
) -> Result<Registration, BoxError> {
    Ok(Registration {
        reg_id: RegId::generate(),
        client_id: client.to_owned(),
        session_id: SessionId::try_from(session)?,
        node_id: NodeId::generate(),
        group: group.parse::<GroupName>()?,
        ops: vec![op.parse::<OpId>()?],
        capacity: 4,
        labels: BTreeMap::new(),
        lease_ttl: LEASE,
        sdk: None,
    })
}

const CREATE: &str = "acme.orders.v1.Orders/Create";
const SHIP: &str = "acme.orders.v1.Orders/Ship";

fn renewal(registration: &Registration, advertised_credits: u32) -> RegRenewal {
    RegRenewal {
        reg_id: registration.reg_id,
        advertised_credits,
    }
}

#[tokio::test]
async fn a_registration_whose_lease_has_passed_is_taken_over_by_another_client_with_a_new_group_ops_and_credits()
 {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    let first = registration("client-a", "session-a", "default", CREATE).unwrap();
    rig.backend.register(first.clone()).await.unwrap();
    rig.backend
        .renew(&first.session_id, &[renewal(&first, 1)])
        .await
        .unwrap();
    rig.clock.advance(LEASE).unwrap();
    let successor = Registration {
        reg_id: first.reg_id,
        ..registration("client-b", "session-b", "other", SHIP).unwrap()
    };

    rig.backend.register(successor.clone()).await.unwrap();

    let listed = rig
        .backend
        .registrations(
            RegFilter::default(),
            Page {
                after: None,
                limit: NonZeroU32::MIN,
            },
        )
        .await
        .unwrap();
    let [info] = listed.items.as_slice() else {
        panic!("{listed:?}");
    };
    assert_eq!(info.registration, successor);
    assert_eq!(
        info.advertised_credits, 4,
        "the credits of the lapsed registration are not the successor's"
    );
    assert_eq!(
        rig.count(&format!(
            "SELECT count(*) FROM \"{}\".registration_ops WHERE reg_id = '{}' AND op = '{SHIP}'",
            rig.schema, first.reg_id
        ))
        .await
        .unwrap(),
        1
    );
    assert_eq!(
        rig.count(&format!(
            "SELECT count(*) FROM \"{}\".registration_ops WHERE reg_id = '{}' AND op = '{CREATE}'",
            rig.schema, first.reg_id
        ))
        .await
        .unwrap(),
        0,
        "the ops of the lapsed registration are not served any more"
    );
}

#[tokio::test]
async fn a_renewal_by_another_session_an_unknown_id_or_a_lapsed_lease_is_gone_and_changes_nothing()
{
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    let held = registration("client-a", "session-a", "default", CREATE).unwrap();
    let lapsed = registration("client-a", "session-a", "default", SHIP).unwrap();
    rig.backend.register(lapsed.clone()).await.unwrap();
    rig.clock.advance(Duration::from_secs(10)).unwrap();
    rig.backend.register(held.clone()).await.unwrap();
    rig.clock.advance(Duration::from_secs(5)).unwrap();
    let unknown = registration("client-a", "session-a", "default", CREATE).unwrap();

    let by_another_session = rig
        .backend
        .renew(
            &SessionId::try_from("session-b").unwrap(),
            &[renewal(&held, 1)],
        )
        .await
        .unwrap();
    let in_order = rig
        .backend
        .renew(
            &held.session_id,
            &[
                renewal(&held, 2),
                renewal(&unknown, 2),
                renewal(&lapsed, 2),
                renewal(&held, 3),
            ],
        )
        .await
        .unwrap();

    assert_eq!(by_another_session, vec![LeaseState::Gone]);
    let renewed_to = Ts::try_from(START + 15_000_000 + 15_000_000).unwrap();
    assert_eq!(
        in_order,
        vec![
            LeaseState::Ok {
                expires_at: renewed_to
            },
            LeaseState::Gone,
            LeaseState::Gone,
            LeaseState::Ok {
                expires_at: renewed_to
            },
        ],
        "one state for each renewal in order, the lease running on from now by its own ttl"
    );
    assert_eq!(
        rig.count(&format!(
            "SELECT advertised_credits FROM \"{}\".registrations WHERE reg_id = '{}'",
            rig.schema, held.reg_id
        ))
        .await
        .unwrap(),
        3,
        "of two renewals of one registration the last one sets the credits"
    );
    assert_eq!(
        rig.count(&format!(
            "SELECT expires_at FROM \"{}\".registrations WHERE reg_id = '{}'",
            rig.schema, lapsed.reg_id
        ))
        .await
        .unwrap(),
        START + 15_000_000,
        "a lapsed lease is not brought back by a renewal"
    );
}

#[tokio::test]
async fn the_credits_a_group_has_used_survive_a_registering_again_and_come_back_with_a_renewal() {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    let responder = registration("client-a", "session-a", "default", CREATE).unwrap();
    rig.backend.register(responder.clone()).await.unwrap();
    administer(
        rig.running.admin_url(),
        &format!(
            "UPDATE \"{}\".registrations SET claimed = 3, advertised_credits = 4",
            rig.schema
        ),
    )
    .await
    .unwrap();
    let op: OpId = CREATE.parse().unwrap();
    let free = |counts: ostrel_backend::types::ClusterCounts| {
        counts
            .free_credits
            .get(&(op.clone(), responder.group.clone()))
            .copied()
    };

    assert_eq!(free(rig.backend.cluster_counts().await.unwrap()), Some(1));
    rig.backend.register(responder.clone()).await.unwrap();
    assert_eq!(
        free(rig.backend.cluster_counts().await.unwrap()),
        Some(1),
        "registering the live registration again leaves what its claims used"
    );
    rig.backend
        .renew(&responder.session_id, &[renewal(&responder, 4)])
        .await
        .unwrap();

    assert_eq!(
        free(rig.backend.cluster_counts().await.unwrap()),
        Some(4),
        "a renewal sets the credits again and the claims since the last one start from nothing"
    );
}
