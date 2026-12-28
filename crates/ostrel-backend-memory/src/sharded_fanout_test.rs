//! Registering and renewing across shards: a shard that is down never stops them on the shards that are up, except
//! the home shard, which every registration needs.

use std::num::NonZeroU32;

use ostrel_backend::types::{LeaseState, Page, RegFilter, RegRenewal};
use ostrel_backend::{Backend, BackendError};

use crate::sharded_races_test::{Gated, gated};
use crate::sharded_test::workers;

fn down(rig: &Gated, shard: u16) {
    rig.shard(shard).faults().make_unavailable(u32::MAX);
}

fn up(rig: &Gated, shard: u16) {
    rig.shard(shard).faults().make_unavailable(0);
}

async fn registered_on(rig: &Gated, shard: u16) -> usize {
    let page = Page {
        after: None,
        limit: NonZeroU32::new(10).unwrap(),
    };
    rig.shard(shard)
        .registrations(RegFilter::default(), page)
        .await
        .unwrap()
        .items
        .len()
}

fn renewal(registration: &ostrel_backend::types::Registration) -> [RegRenewal; 1] {
    [RegRenewal {
        reg_id: registration.reg_id,
        advertised_credits: 2,
    }]
}

#[tokio::test]
async fn a_registration_is_made_on_the_shards_that_are_up_though_another_is_down() {
    let rig = gated();
    let registration = workers();
    down(&rig, 2);

    let made = rig.router.register(registration.clone()).await;

    assert_eq!(made.unwrap(), registration.reg_id);
    up(&rig, 2);
    let held: Vec<usize> = vec![
        registered_on(&rig, 0).await,
        registered_on(&rig, 1).await,
        registered_on(&rig, 2).await,
        registered_on(&rig, 3).await,
    ];
    assert_eq!(held, vec![1, 1, 0, 1]);
}

#[tokio::test]
async fn a_registration_is_refused_while_the_home_shard_is_down_and_made_nowhere() {
    let rig = gated();
    let registration = workers();
    down(&rig, 0);

    let made = rig.router.register(registration.clone()).await;

    assert!(
        matches!(made, Err(BackendError::NotExecuted { .. })),
        "{made:?}"
    );
    up(&rig, 0);
    let held: Vec<usize> = vec![
        registered_on(&rig, 0).await,
        registered_on(&rig, 1).await,
        registered_on(&rig, 2).await,
        registered_on(&rig, 3).await,
    ];
    assert_eq!(held, vec![0, 0, 0, 0]);
}

#[tokio::test]
async fn a_renewal_is_answered_by_the_shards_that_are_up_though_another_is_down() {
    let rig = gated();
    let registration = workers();
    rig.router.register(registration.clone()).await.unwrap();
    let before = rig
        .router
        .renew(&registration.session_id, &renewal(&registration))
        .await
        .unwrap();
    down(&rig, 3);

    let renewed = rig
        .router
        .renew(&registration.session_id, &renewal(&registration))
        .await;

    assert_eq!(renewed.unwrap(), before);
    assert!(matches!(before[0], LeaseState::Ok { .. }));
}

#[tokio::test]
async fn a_renewal_is_refused_while_the_home_shard_is_down() {
    let rig = gated();
    let registration = workers();
    rig.router.register(registration.clone()).await.unwrap();
    down(&rig, 0);

    let renewed = rig
        .router
        .renew(&registration.session_id, &renewal(&registration))
        .await;

    assert!(
        matches!(renewed, Err(BackendError::NotExecuted { .. })),
        "{renewed:?}"
    );
}

#[tokio::test]
async fn a_shard_that_missed_a_registration_answers_gone_when_it_returns_so_the_responder_registers_again()
 {
    let rig = gated();
    let registration = workers();
    down(&rig, 2);
    rig.router.register(registration.clone()).await.unwrap();
    up(&rig, 2);

    let renewed = rig
        .router
        .renew(&registration.session_id, &renewal(&registration))
        .await
        .unwrap();

    assert_eq!(renewed, vec![LeaseState::Gone]);
}
