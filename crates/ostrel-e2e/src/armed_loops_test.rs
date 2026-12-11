use super::*;

fn loops(held: &[(&str, u64, bool)]) -> BTreeMap<String, Armed> {
    held.iter()
        .map(|(label, generation, asleep)| {
            (
                (*label).to_owned(),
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
        "x 1 label",
        "1 2 label",
        "1 1",
        "1 1 ",
        "",
        "label",
        "-1 1 label",
    ] {
        let text = format!("1 1 fine\n{line}\n");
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
