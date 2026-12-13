use super::*;

use ostrel_sdk::Wait;

fn loops(held: &[(&str, u64, bool)]) -> BTreeMap<Slot, Armed> {
    held.iter()
        .map(|(label, generation, asleep)| {
            (
                Slot {
                    label: (*label).to_owned(),
                    id: 0,
                },
                Armed {
                    generation: *generation,
                    asleep: *asleep,
                },
            )
        })
        .collect()
}

#[test]
fn what_a_node_published_is_read_back_whole() {
    let held = loops(&[
        ("reaper:attempt_lease", 3, true),
        ("reaper:wait", 1, false),
        ("sweeper", 12, true),
    ]);

    assert_eq!(decode(&encode(&held)), Ok(held));
}

#[test]
fn nothing_published_is_no_loop() {
    assert_eq!(decode(""), Ok(BTreeMap::new()));
}

#[test]
fn a_line_that_is_no_loop_is_refused_with_the_line() {
    for line in [
        "x 1 0 label",
        "1 2 0 label",
        "1 1 0",
        "1 1 0 ",
        "1 1 label",
        "1 1 x label",
        "1 1 -1 label",
        "",
        "label",
        "-1 1 0 label",
    ] {
        let text = format!("1 1 0 fine\n{line}\n");
        assert_eq!(
            decode(&text),
            Err(Unreadable {
                line: line.to_owned()
            }),
            "{line:?}"
        );
    }
}

#[test]
fn a_loop_is_asleep_at_its_generation_only_while_it_sleeps() {
    let held = loops(&[("a", 4, true), ("b", 4, false)]);

    assert_eq!(asleep_at(&held, "a"), Some(4));
    assert_eq!(asleep_at(&held, "b"), None);
    assert_eq!(asleep_at(&held, "absent"), None);
}

#[test]
fn a_loop_that_sleeps_at_the_generation_it_slept_at_has_not_slept_again() {
    assert_eq!(asleep_after(&loops(&[("a", 4, true)]), "a", 4), None);
}

#[test]
fn a_loop_of_a_later_generation_that_is_awake_has_not_slept_again_yet() {
    assert_eq!(asleep_after(&loops(&[("a", 5, false)]), "a", 4), None);
}

#[test]
fn a_loop_of_a_later_generation_that_sleeps_has_slept_again() {
    assert_eq!(asleep_after(&loops(&[("a", 5, true)]), "a", 4), Some(5));
    assert_eq!(asleep_after(&loops(&[("a", 9, true)]), "a", 4), Some(9));
}

#[test]
fn a_loop_nobody_announced_has_not_slept_again() {
    assert_eq!(asleep_after(&loops(&[("other", 9, true)]), "a", 0), None);
}

#[test]
fn a_move_that_lands_before_the_loop_reads_the_clock_again_is_not_the_loop_asleep_again() {
    let after = 1;
    let seen = [
        loops(&[("a", 1, true)]),
        loops(&[("a", 1, false)]),
        loops(&[("a", 2, true)]),
    ];

    let slept_again: Vec<Option<u64>> = seen
        .iter()
        .map(|state| asleep_after(state, "a", after))
        .collect();

    assert_eq!(slept_again, vec![None, None, Some(2)]);
}

fn generations(held: &[(&str, u64)]) -> BTreeMap<String, u64> {
    held.iter()
        .map(|(label, generation)| ((*label).to_owned(), *generation))
        .collect()
}

#[test]
fn every_instance_of_a_kind_asleep_is_read_with_the_generation_it_sleeps_at() {
    let held = loops(&[
        ("keepalive:a", 2, true),
        ("keepalive:b", 5, true),
        ("sweeper", 9, false),
    ]);

    assert_eq!(
        every_instance_asleep_after(&held, "keepalive", &BTreeMap::new()),
        Some(generations(&[("keepalive:a", 2), ("keepalive:b", 5)]))
    );
}

#[test]
fn an_instance_awake_while_another_sleeps_is_not_every_instance_asleep() {
    let held = loops(&[("keepalive:a", 2, true), ("keepalive:b", 5, false)]);

    assert_eq!(
        every_instance_asleep_after(&held, "keepalive", &BTreeMap::new()),
        None
    );
}

#[test]
fn no_live_instance_is_not_every_instance_asleep() {
    let held = loops(&[("sweeper", 9, true), ("session-claim:s", 1, true)]);

    assert_eq!(
        every_instance_asleep_after(&held, "keepalive", &BTreeMap::new()),
        None
    );
}

#[test]
fn an_instance_that_has_not_slept_again_since_the_last_move_is_waited_for() {
    let held = loops(&[("keepalive:a", 2, true), ("keepalive:b", 3, true)]);

    assert_eq!(
        every_instance_asleep_after(&held, "keepalive", &generations(&[("keepalive:a", 2)])),
        None,
        "a sleeps at the generation it was moved at"
    );
    assert_eq!(
        every_instance_asleep_after(&held, "keepalive", &generations(&[("keepalive:a", 1)])),
        Some(generations(&[("keepalive:a", 2), ("keepalive:b", 3)])),
        "a slept again after it was moved at, and b is an instance that was not there"
    );
}

#[test]
fn an_instance_that_ended_since_the_last_move_is_not_waited_for() {
    let held = loops(&[("keepalive:b", 1, true)]);

    assert_eq!(
        every_instance_asleep_after(&held, "keepalive", &generations(&[("keepalive:a", 4)])),
        Some(generations(&[("keepalive:b", 1)]))
    );
}

#[test]
fn a_kind_names_only_its_own_instances() {
    let held = loops(&[
        ("keepalive:a", 1, true),
        ("keepalive-other:a", 1, false),
        ("keepalive", 1, false),
    ]);

    assert_eq!(
        every_instance_asleep_after(&held, "keepalive", &BTreeMap::new()),
        Some(generations(&[("keepalive:a", 1)]))
    );
}

#[test]
fn the_instances_of_a_kind_all_asleep_are_counted() {
    let held = loops(&[
        ("retry-timer:a", 2, true),
        ("retry-timer:b", 5, true),
        ("sweeper", 9, false),
    ]);

    assert_eq!(instances_all_asleep(&held, "retry-timer"), Some(2));
}

#[test]
fn an_awake_instance_of_the_kind_is_not_all_asleep() {
    let held = loops(&[("retry-timer:a", 2, true), ("retry-timer:b", 5, false)]);

    assert_eq!(instances_all_asleep(&held, "retry-timer"), None);
}

#[test]
fn no_instance_of_the_kind_is_all_asleep_with_a_count_of_zero() {
    let held = loops(&[("sweeper", 9, false), ("retry-timer-other:a", 1, false)]);

    assert_eq!(instances_all_asleep(&held, "retry-timer"), Some(0));
}

fn instances(held: &[(&str, u64, u64, bool)]) -> BTreeMap<Slot, Armed> {
    held.iter()
        .map(|(label, id, generation, asleep)| {
            (
                Slot {
                    label: (*label).to_owned(),
                    id: *id,
                },
                Armed {
                    generation: *generation,
                    asleep: *asleep,
                },
            )
        })
        .collect()
}

#[test]
fn two_instances_of_one_label_are_published_and_read_back_apart() {
    let held = instances(&[("keepalive:a", 1, 2, true), ("keepalive:a", 2, 0, false)]);

    assert_eq!(decode(&encode(&held)), Ok(held));
}

#[test]
fn a_label_with_two_live_instances_is_asleep_only_when_both_sleep() {
    let one_awake = instances(&[("keepalive:a", 1, 2, true), ("keepalive:a", 2, 0, false)]);
    let both = instances(&[("keepalive:a", 1, 2, true), ("keepalive:a", 2, 5, true)]);

    assert_eq!(asleep_at(&one_awake, "keepalive:a"), None);
    assert_eq!(asleep_at(&both, "keepalive:a"), Some(2));
}

#[test]
fn a_label_with_two_live_instances_has_slept_again_only_when_both_did() {
    let both = instances(&[("keepalive:a", 1, 2, true), ("keepalive:a", 2, 5, true)]);

    assert_eq!(asleep_after(&both, "keepalive:a", 1), Some(2));
    assert_eq!(asleep_after(&both, "keepalive:a", 2), None);
}

#[test]
fn two_instances_of_one_label_are_waited_for_each_by_its_own_generation() {
    let held = instances(&[("keepalive:a", 1, 3, true), ("keepalive:a", 2, 1, true)]);

    assert_eq!(
        every_instance_asleep_after(
            &held,
            "keepalive",
            &generations(&[("keepalive:a#1", 2), ("keepalive:a#2", 1)])
        ),
        None,
        "the second instance sleeps at the generation it was moved at"
    );
    assert_eq!(
        every_instance_asleep_after(
            &held,
            "keepalive",
            &generations(&[("keepalive:a#1", 2), ("keepalive:a#2", 0)])
        ),
        Some(generations(&[("keepalive:a#1", 3), ("keepalive:a#2", 1)]))
    );
}

#[test]
fn exactly_the_wanted_instances_of_a_label_asleep_are_read_with_their_generations() {
    let held = instances(&[
        ("attachment-poll:c_1", 1, 3, true),
        ("attachment-poll:c_1", 2, 1, true),
    ]);

    assert_eq!(
        exactly_asleep_after(&held, "attachment-poll:c_1", 2, &BTreeMap::new()),
        Some(generations(&[
            ("attachment-poll:c_1#1", 3),
            ("attachment-poll:c_1#2", 1)
        ]))
    );
}

#[test]
fn one_instance_of_two_wanted_is_not_exactly_two_asleep() {
    let held = instances(&[("attachment-poll:c_1", 1, 3, true)]);

    assert_eq!(
        exactly_asleep_after(&held, "attachment-poll:c_1", 2, &BTreeMap::new()),
        None
    );
}

#[test]
fn a_third_instance_is_not_exactly_two_asleep() {
    let held = instances(&[
        ("attachment-poll:c_1", 1, 3, true),
        ("attachment-poll:c_1", 2, 1, true),
        ("attachment-poll:c_1", 3, 1, true),
    ]);

    assert_eq!(
        exactly_asleep_after(&held, "attachment-poll:c_1", 2, &BTreeMap::new()),
        None
    );
}

#[test]
fn an_awake_instance_among_the_wanted_is_not_asleep() {
    let held = instances(&[
        ("attachment-poll:c_1", 1, 3, true),
        ("attachment-poll:c_1", 2, 1, false),
    ]);

    assert_eq!(
        exactly_asleep_after(&held, "attachment-poll:c_1", 2, &BTreeMap::new()),
        None
    );
}

#[test]
fn each_of_the_wanted_instances_must_have_slept_again_since_its_own_last_move() {
    let held = instances(&[
        ("attachment-poll:c_1", 1, 3, true),
        ("attachment-poll:c_1", 2, 1, true),
    ]);

    assert_eq!(
        exactly_asleep_after(
            &held,
            "attachment-poll:c_1",
            2,
            &generations(&[("attachment-poll:c_1#1", 2), ("attachment-poll:c_1#2", 1)])
        ),
        None
    );
}

#[test]
fn the_instances_of_another_call_do_not_count_for_this_one() {
    let held = instances(&[
        ("attachment-poll:c_1", 1, 3, true),
        ("attachment-poll:c_10", 2, 1, true),
    ]);

    assert_eq!(
        exactly_asleep_after(&held, "attachment-poll:c_1", 2, &BTreeMap::new()),
        None
    );
    assert!(exactly_present(&held, "attachment-poll:c_1", 1));
}

#[test]
fn instances_are_present_whether_they_sleep_or_not_and_only_in_the_exact_number() {
    let held = instances(&[
        ("call-watch:c_1", 1, 0, false),
        ("call-watch:c_1", 2, 4, true),
    ]);

    assert!(exactly_present(&held, "call-watch:c_1", 2));
    assert!(!exactly_present(&held, "call-watch:c_1", 1));
    assert!(!exactly_present(&held, "call-watch:c_1", 3));
    assert!(!exactly_present(&held, "call-watch:c_2", 1));
}

#[test]
fn an_instance_the_known_ones_do_not_name_that_sleeps_is_the_fresh_one() {
    let held = loops(&[("session-claim:a", 4, true), ("session-claim:b", 1, true)]);

    assert_eq!(
        fresh_instances_asleep(
            &held,
            "session-claim",
            &generations(&[("session-claim:a", 2)])
        ),
        Some(generations(&[("session-claim:b", 1)]))
    );
}

#[test]
fn a_fresh_instance_that_is_awake_is_waited_for() {
    let held = loops(&[("session-claim:a", 4, true), ("session-claim:b", 1, false)]);

    assert_eq!(
        fresh_instances_asleep(
            &held,
            "session-claim",
            &generations(&[("session-claim:a", 2)])
        ),
        None
    );
}

#[test]
fn no_instance_beyond_the_known_ones_is_no_fresh_instance() {
    let held = loops(&[("session-claim:a", 4, true)]);

    assert_eq!(
        fresh_instances_asleep(
            &held,
            "session-claim",
            &generations(&[("session-claim:a", 2)])
        ),
        None,
        "the known instance sleeping is the Session the scenario already has, not a new one"
    );
}

#[test]
fn a_known_instance_that_is_awake_does_not_hold_back_the_fresh_one() {
    let held = loops(&[("session-claim:a", 4, false), ("session-claim:b", 1, true)]);

    assert_eq!(
        fresh_instances_asleep(
            &held,
            "session-claim",
            &generations(&[("session-claim:a", 2)])
        ),
        Some(generations(&[("session-claim:b", 1)]))
    );
}

#[test]
fn only_the_kind_asked_for_is_fresh() {
    let held = loops(&[("keepalive:x", 1, true), ("session-claim", 1, true)]);

    assert_eq!(
        fresh_instances_asleep(&held, "session-claim", &BTreeMap::new()),
        None
    );
}

fn tallies(held: &[(&str, u64)]) -> BTreeMap<String, u64> {
    held.iter()
        .map(|(name, count)| ((*name).to_owned(), *count))
        .collect()
}

#[test]
fn an_answer_with_loops_and_tallies_is_read_back_whole() {
    let answer = Answer {
        loops: loops(&[("reaper:wait", 3, true), ("wake-queue", 1, false)]),
        tallies: tallies(&[
            ("membership-handled:acme.orders.v1.Orders/Create", 2),
            ("wakes-requested", 5),
        ]),
    };

    assert_eq!(decode_answer(&encode_answer(&answer)), Ok(answer));
}

#[test]
fn an_answer_of_nothing_is_a_whole_answer() {
    assert_eq!(encode_answer(&Answer::default()), "end\n");
    assert_eq!(decode_answer("end\n"), Ok(Answer::default()));
}

#[test]
fn an_answer_the_connection_cut_short_is_unreadable_with_no_line() {
    for cut in ["", "1 1 0 sweeper\n", "# 1 wakes-served\n"] {
        assert_eq!(
            decode_answer(cut),
            Err(Unreadable {
                line: String::new()
            }),
            "{cut:?}"
        );
    }
}

#[test]
fn a_tally_line_that_is_no_count_and_a_name_is_refused_with_the_line() {
    for line in ["# x name", "# 1", "# 1 ", "# -1 name", "#1 name", "# "] {
        let text = format!("{line}\nend\n");

        assert_eq!(
            decode_answer(&text),
            Err(Unreadable {
                line: line.to_owned()
            }),
            "{line:?}"
        );
    }
}

#[test]
fn a_tally_of_a_name_that_holds_spaces_is_read_whole() {
    let answer = Answer {
        loops: BTreeMap::new(),
        tallies: tallies(&[("a name with spaces", 7)]),
    };

    assert_eq!(decode_answer(&encode_answer(&answer)), Ok(answer));
}

#[test]
fn a_tally_at_least_is_read_at_the_count_and_over_it_and_never_under_it() {
    let answer = Answer {
        loops: BTreeMap::new(),
        tallies: tallies(&[("wakes-served", 3)]),
    };

    assert!(!tally_at_least(&answer, "wakes-served", 4));
    assert!(tally_at_least(&answer, "wakes-served", 3));
    assert!(tally_at_least(&answer, "wakes-served", 0));
    assert!(!tally_at_least(&answer, "wakes-requested", 1));
    assert!(
        tally_at_least(&answer, "wakes-requested", 0),
        "a tally nothing counted is zero"
    );
}

#[test]
fn the_wakes_are_settled_once_the_served_and_the_dropped_reach_the_requested() {
    let at = |requested, served, dropped| Answer {
        loops: BTreeMap::new(),
        tallies: tallies(&[
            ("wakes-requested", requested),
            ("wakes-served", served),
            ("wakes-dropped", dropped),
        ]),
    };

    assert!(!wakes_settled(&at(2, 1, 0), 2), "one served of two");
    assert!(!wakes_settled(&at(2, 0, 1), 2), "one dropped of two");
    assert!(wakes_settled(&at(2, 1, 1), 2), "one served and one dropped");
    assert!(wakes_settled(&at(2, 2, 0), 2));
    assert!(
        !wakes_settled(&at(3, 1, 0), 3),
        "a request the scenario read counts however many more came"
    );
    assert!(
        wakes_settled(&at(3, 3, 0), 2),
        "more than it read is enough"
    );
    assert!(
        wakes_settled(&Answer::default(), 0),
        "nothing was requested"
    );
    assert!(!wakes_settled(&Answer::default(), 1));
}

const REATTACH: Wait = Wait::named("sdk-reattach-backoff");

fn answered(tallies: &[(&str, u64)], loops: BTreeMap<Slot, Armed>) -> Answer {
    Answer {
        loops,
        tallies: tallies
            .iter()
            .map(|(name, count)| ((*name).to_owned(), *count))
            .collect(),
    }
}

#[test]
fn a_timer_of_the_sdk_that_never_began_a_wait_has_seen_nothing_and_is_not_settled() {
    let seen = wait_seen(&Answer::default(), REATTACH);

    assert_eq!(
        seen,
        WaitSeen {
            started: 0,
            ended: 0,
            asleep: 0
        }
    );
    assert!(!seen.settled());
}

#[test]
fn a_wait_that_began_and_is_asleep_is_settled_whatever_ended_before_it() {
    let answer = answered(
        &[
            ("sdk-reattach-backoff:started", 2),
            ("sdk-reattach-backoff:ended", 1),
            ("sdk-other:started", 9),
        ],
        loops(&[("sdk-reattach-backoff", 4, true), ("sdk-other", 1, true)]),
    );

    let seen = wait_seen(&answer, REATTACH);

    assert_eq!(
        seen,
        WaitSeen {
            started: 2,
            ended: 1,
            asleep: 1
        }
    );
    assert!(seen.settled());
}

#[test]
fn a_wait_that_began_and_ended_without_ever_sleeping_is_settled_and_one_still_to_be_registered_is_not()
 {
    let ran_to_its_end = answered(
        &[
            ("sdk-reattach-backoff:started", 1),
            ("sdk-reattach-backoff:ended", 1),
        ],
        BTreeMap::new(),
    );
    let begun_and_not_asleep_yet =
        answered(&[("sdk-reattach-backoff:started", 1)], BTreeMap::new());

    assert!(wait_seen(&ran_to_its_end, REATTACH).settled());
    assert!(!wait_seen(&begun_and_not_asleep_yet, REATTACH).settled());
}

#[test]
fn a_wait_that_began_and_whose_loop_reads_awake_is_not_settled_until_it_ended() {
    let woken_and_not_ended = answered(
        &[("sdk-reattach-backoff:started", 1)],
        loops(&[("sdk-reattach-backoff", 2, false)]),
    );

    assert!(!wait_seen(&woken_and_not_ended, REATTACH).settled());
}

#[test]
fn each_live_instance_of_a_label_says_whether_it_sleeps_and_no_other_label_is_counted() {
    let held = instances(&[
        ("stream-poll:c_1", 2, 0, false),
        ("stream-poll:c_1", 1, 4, true),
        ("stream-poll:c_2", 1, 5, true),
    ]);

    assert_eq!(sleeps_of(&held, "stream-poll:c_1"), [true, false]);
    assert_eq!(sleeps_of(&held, "stream-poll:c_2"), [true]);
    assert_eq!(sleeps_of(&held, "stream-poll:c_3"), Vec::<bool>::new());
}
