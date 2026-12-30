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

mod calls_shown {
    use ostrel_backend::ShardIndex;
    use ostrel_backend::types::{CallFilter, CallsShown, Cursor};
    use ostrel_gateway_proto::identifiers::CallId;

    use super::*;

    fn page_of(limit: u32, after: Option<Cursor>) -> Page {
        Page {
            after,
            limit: NonZeroU32::new(limit).unwrap(),
        }
    }

    async fn admit_in(rig: &Gated, shard: u16) -> CallId {
        let call = rig.call_in(shard, Vec::new());
        let id = call.call_id;
        rig.router.admit(call).await.unwrap();
        id
    }

    fn ids(shown: &CallsShown) -> Vec<CallId> {
        shown
            .shown()
            .items
            .iter()
            .map(|call| call.call_id)
            .collect()
    }

    #[tokio::test]
    async fn every_shard_answering_is_a_complete_listing() {
        let rig = gated();
        admit_in(&rig, 0).await;
        admit_in(&rig, 2).await;

        let shown = rig
            .router
            .calls_shown(CallFilter::default(), page_of(10, None))
            .await
            .unwrap();

        assert!(matches!(shown, CallsShown::Complete(_)), "{shown:?}");
        assert_eq!(shown.shown().items.len(), 2);
        assert_eq!(shown.unanswered().len(), 0);
    }

    #[tokio::test]
    async fn a_shard_down_leaves_the_calls_of_the_others_and_is_named() {
        let rig = gated();
        let mut kept = vec![admit_in(&rig, 0).await, admit_in(&rig, 2).await];
        kept.sort();
        admit_in(&rig, 1).await;
        down(&rig, 1);

        let shown = rig
            .router
            .calls_shown(CallFilter::default(), page_of(10, None))
            .await
            .unwrap();

        assert!(matches!(shown, CallsShown::Partial { .. }), "{shown:?}");
        assert_eq!(ids(&shown), kept);
        assert_eq!(shown.unanswered(), [ShardIndex::new(1)]);
    }

    #[tokio::test]
    async fn a_contract_is_not_deleted_while_a_shard_that_may_hold_a_live_call_of_its_ops_does_not_answer()
     {
        use std::collections::BTreeSet;

        use bytes::Bytes;
        use ostrel_backend::types::{ContractDeletion, RevisionWrite, Seq};
        use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};

        let rig = gated();
        let package: ContractPackage = "acme.orders.v1".parse().unwrap();
        let ops: BTreeSet<OpId> = BTreeSet::from([crate::state::test_support::create()]);
        rig.router
            .put_revision(
                RevisionWrite {
                    package: package.clone(),
                    content_hash: format!("sha256:{:1<64}", "").parse().unwrap(),
                    descriptor_set: Bytes::from_static(b"one"),
                    pushed_by: "admin".to_owned(),
                    forced: false,
                    change_summary: String::new(),
                },
                Seq::from(0),
            )
            .await
            .unwrap();
        admit_in(&rig, 2).await;
        down(&rig, 2);

        let answer = rig
            .router
            .delete_contract(&package, Seq::from(1), &ops)
            .await;

        assert!(
            matches!(answer, Err(BackendError::NotExecuted { .. })),
            "a deletion that skipped the shard would be {:?}",
            ContractDeletion::InUse { ops },
        );
    }

    #[tokio::test]
    async fn the_same_listing_by_calls_still_fails_while_a_shard_is_down() {
        let rig = gated();
        admit_in(&rig, 0).await;
        down(&rig, 1);

        let refused = rig
            .router
            .calls(CallFilter::default(), page_of(10, None))
            .await;

        assert!(
            matches!(refused, Err(BackendError::NotExecuted { .. })),
            "{refused:?}"
        );
    }

    #[tokio::test]
    async fn the_counts_and_the_listing_that_fail_name_the_shard_that_did_not_answer() {
        let rig = gated();
        down(&rig, 1);

        let counts = rig.router.cluster_counts().await.unwrap_err();
        let calls = rig
            .router
            .calls(CallFilter::default(), page_of(10, None))
            .await
            .unwrap_err();

        assert_eq!(
            ostrel_backend::ShardUnanswered::of(&counts),
            Some(ShardIndex::new(1))
        );
        assert_eq!(
            ostrel_backend::ShardUnanswered::of(&calls),
            Some(ShardIndex::new(1))
        );
    }

    #[tokio::test]
    async fn the_home_shard_down_fails_the_listing_for_display_too() {
        let rig = gated();
        admit_in(&rig, 1).await;
        down(&rig, 0);

        let refused = rig
            .router
            .calls_shown(CallFilter::default(), page_of(10, None))
            .await;

        assert!(
            matches!(refused, Err(BackendError::NotExecuted { .. })),
            "{refused:?}"
        );
    }

    #[tokio::test]
    async fn a_shard_that_was_down_for_an_earlier_page_is_still_named_after_it_is_back() {
        let rig = gated();
        for _ in 0..3 {
            admit_in(&rig, 0).await;
            admit_in(&rig, 2).await;
        }
        admit_in(&rig, 1).await;
        down(&rig, 1);

        let first = rig
            .router
            .calls_shown(CallFilter::default(), page_of(2, None))
            .await
            .unwrap();
        up(&rig, 1);
        let second = rig
            .router
            .calls_shown(
                CallFilter::default(),
                page_of(2, first.shown().next.clone()),
            )
            .await
            .unwrap();
        let restarted = rig
            .router
            .calls_shown(CallFilter::default(), page_of(2, None))
            .await
            .unwrap();

        assert_eq!(first.unanswered(), [ShardIndex::new(1)]);
        assert_eq!(
            second.unanswered(),
            [ShardIndex::new(1)],
            "the calls of shard 1 that sort before this page are missing from the listing"
        );
        assert_eq!(restarted.unanswered().len(), 0);
    }

    #[tokio::test]
    async fn the_shards_that_did_not_answer_an_earlier_page_and_this_one_are_named_together() {
        let rig = gated();
        for _ in 0..3 {
            admit_in(&rig, 0).await;
            admit_in(&rig, 2).await;
        }
        admit_in(&rig, 1).await;
        admit_in(&rig, 3).await;
        down(&rig, 1);
        let first = rig
            .router
            .calls_shown(CallFilter::default(), page_of(2, None))
            .await
            .unwrap();
        up(&rig, 1);
        down(&rig, 3);

        let second = rig
            .router
            .calls_shown(
                CallFilter::default(),
                page_of(2, first.shown().next.clone()),
            )
            .await
            .unwrap();
        up(&rig, 3);
        let third = rig
            .router
            .calls_shown(
                CallFilter::default(),
                page_of(2, second.shown().next.clone()),
            )
            .await
            .unwrap();

        assert_eq!(
            second.unanswered(),
            [ShardIndex::new(1), ShardIndex::new(3)]
        );
        assert_eq!(third.unanswered(), [ShardIndex::new(1), ShardIndex::new(3)]);
    }

    #[tokio::test]
    async fn a_cursor_that_names_a_shard_the_deployment_does_not_have_is_refused() {
        let rig = gated();
        admit_in(&rig, 0).await;

        let refused = rig
            .router
            .calls_shown(
                CallFilter::default(),
                page_of(
                    2,
                    Some(Cursor::try_from("c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01+9").unwrap()),
                ),
            )
            .await;

        assert!(
            matches!(refused, Err(BackendError::Invalid { .. })),
            "{refused:?}"
        );
    }

    #[tokio::test]
    async fn a_cursor_whose_shard_list_is_not_numbers_is_refused() {
        let rig = gated();
        admit_in(&rig, 0).await;

        let refused = rig
            .router
            .calls_shown(
                CallFilter::default(),
                page_of(
                    2,
                    Some(Cursor::try_from("c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01+x").unwrap()),
                ),
            )
            .await;

        assert!(
            matches!(refused, Err(BackendError::Invalid { .. })),
            "{refused:?}"
        );
    }

    #[tokio::test]
    async fn paging_across_a_shard_going_down_names_it_from_that_page_on_and_a_restart_forgets_it()
    {
        let rig = gated();
        let mut all = vec![
            admit_in(&rig, 0).await,
            admit_in(&rig, 1).await,
            admit_in(&rig, 2).await,
            admit_in(&rig, 3).await,
        ];
        all.sort();

        let first = rig
            .router
            .calls_shown(CallFilter::default(), page_of(2, None))
            .await
            .unwrap();
        down(&rig, 3);
        let second = rig
            .router
            .calls_shown(
                CallFilter::default(),
                page_of(2, first.shown().next.clone()),
            )
            .await
            .unwrap();
        up(&rig, 3);
        let restarted = rig
            .router
            .calls_shown(CallFilter::default(), page_of(10, None))
            .await
            .unwrap();

        assert_eq!(first.unanswered().len(), 0);
        assert_eq!(ids(&first), all[..2].to_vec());
        assert_eq!(second.unanswered(), [ShardIndex::new(3)]);
        assert!(
            ids(&second).iter().all(|id| all.contains(id)) && ids(&second).len() <= 2,
            "{second:?}"
        );
        assert_eq!(restarted.unanswered().len(), 0);
        assert_eq!(ids(&restarted), all);
    }
}
