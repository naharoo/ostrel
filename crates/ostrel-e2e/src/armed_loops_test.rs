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
