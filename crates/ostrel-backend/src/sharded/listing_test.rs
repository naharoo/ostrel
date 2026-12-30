use super::*;

fn fetched(items: &[u32], more: bool) -> Fetched<u32> {
    Fetched {
        items: items.to_vec(),
        more,
    }
}

#[test]
fn the_merge_takes_the_smallest_keys_first_and_reports_what_is_left() {
    let merged = merge(
        vec![fetched(&[1, 4, 6], false), fetched(&[2, 3, 9], false)],
        4,
        |item| *item,
    );

    assert_eq!(merged.items, vec![1, 2, 3, 4]);
    assert!(merged.more);
}

#[test]
fn a_merge_that_takes_everything_there_is_has_nothing_left() {
    let merged = merge(
        vec![fetched(&[1, 4], false), fetched(&[2], false)],
        3,
        |item| *item,
    );

    assert_eq!(merged.items, vec![1, 2, 4]);
    assert!(!merged.more);
}

#[test]
fn a_shard_with_more_beyond_its_page_leaves_more_though_the_merge_took_all_its_items() {
    let merged = merge(
        vec![fetched(&[1, 2], true), fetched(&[], false)],
        2,
        |item| *item,
    );

    assert_eq!(merged.items, vec![1, 2]);
    assert!(merged.more);
}

#[test]
fn equal_keys_come_out_in_the_order_of_the_shards() {
    let merged = merge(
        vec![fetched(&[10, 30], false), fetched(&[11, 31], false)],
        4,
        |item| *item / 10,
    );

    assert_eq!(merged.items, vec![10, 11, 30, 31]);
}

#[test]
fn shards_with_nothing_list_nothing() {
    let merged = merge(
        vec![fetched(&[], false), fetched(&[], false)],
        3,
        |item: &u32| *item,
    );

    assert_eq!(merged.items, Vec::<u32>::new());
    assert!(!merged.more);
}

#[test]
fn no_shard_lists_nothing() {
    let merged = merge(Vec::<Fetched<u32>>::new(), 3, |item: &u32| *item);

    assert_eq!(merged.items, Vec::<u32>::new());
    assert!(!merged.more);
}

mod answers {
    use super::*;

    fn not_executed() -> BackendError {
        BackendError::NotExecuted {
            source: "no connection".into(),
        }
    }

    fn ambiguous() -> BackendError {
        BackendError::Ambiguous {
            source: "timed out".into(),
        }
    }

    fn internal() -> BackendError {
        BackendError::Internal {
            source: "corrupt".into(),
        }
    }

    fn home() -> ShardIndex {
        ShardIndex::new(0)
    }

    #[test]
    fn shards_that_all_answered_leave_nothing_unanswered() {
        let all = answered(
            vec![Ok(fetched(&[1], false)), Ok(fetched(&[2], false))],
            home(),
        )
        .unwrap();

        assert_eq!(all.fetched.len(), 2);
        assert_eq!(all.unanswered.len(), 0);
    }

    #[test]
    fn a_shard_that_was_not_reached_or_did_not_answer_in_time_is_named_and_the_others_are_kept() {
        let some = answered(
            vec![
                Ok(fetched(&[1], false)),
                Err(not_executed()),
                Ok(fetched(&[3], false)),
                Err(ambiguous()),
            ],
            home(),
        )
        .unwrap();

        assert_eq!(some.fetched.len(), 2);
        assert_eq!(
            some.unanswered,
            vec![ShardIndex::new(1), ShardIndex::new(3)]
        );
    }

    #[test]
    fn a_failure_that_is_not_a_shard_out_of_reach_fails_the_listing() {
        let refused = answered(vec![Ok(fetched(&[1], false)), Err(internal())], home());

        assert!(matches!(refused, Err(BackendError::Internal { .. })));
    }

    #[test]
    fn the_home_shard_out_of_reach_fails_the_listing_as_it_always_did() {
        let refused = answered(vec![Err(not_executed()), Ok(fetched(&[2], false))], home());

        assert!(matches!(refused, Err(BackendError::NotExecuted { .. })));
    }

    #[test]
    fn a_failure_that_is_not_out_of_reach_wins_over_a_shard_that_is() {
        let refused = answered(
            vec![
                Ok(fetched(&[1], false)),
                Err(not_executed()),
                Err(internal()),
            ],
            home(),
        );

        assert!(matches!(refused, Err(BackendError::Internal { .. })));
    }
}
