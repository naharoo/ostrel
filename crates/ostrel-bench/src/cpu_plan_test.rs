use crate::cpu_plan::{
    CpuListError, CpuPlan, CpuPlanError, QuotaError, QuotaReading, Sharing, format_cpu_list,
    parse_cpu_list, plan, quota_reading_of,
};

#[test]
fn a_list_names_single_cpus_and_ranges_in_the_order_written() {
    assert_eq!(parse_cpu_list("0-3").unwrap(), [0, 1, 2, 3]);
    assert_eq!(parse_cpu_list("0,2,4").unwrap(), [0, 2, 4]);
    assert_eq!(parse_cpu_list("0-1,4-5").unwrap(), [0, 1, 4, 5]);
    assert_eq!(parse_cpu_list("7").unwrap(), [7]);
    assert_eq!(parse_cpu_list("6,2-3\n").unwrap(), [6, 2, 3]);
}

#[test]
fn a_list_that_is_empty_is_refused() {
    assert_eq!(parse_cpu_list(""), Err(CpuListError::Empty));
    assert_eq!(parse_cpu_list("\n"), Err(CpuListError::Empty));
}

#[test]
fn a_piece_that_is_not_a_cpu_is_refused_with_the_piece_and_the_list() {
    for (list, piece) in [
        ("a", "a"),
        ("1-", "1-"),
        ("0,,1", ""),
        ("-2", "-2"),
        ("1-2-3", "1-2-3"),
    ] {
        assert_eq!(
            parse_cpu_list(list),
            Err(CpuListError::Malformed {
                list: list.to_owned(),
                piece: piece.to_owned()
            }),
            "{list}"
        );
    }
}

#[test]
fn a_range_that_runs_backwards_is_refused() {
    let error = parse_cpu_list("3-1").unwrap_err();

    assert_eq!(
        error,
        CpuListError::Reversed {
            piece: "3-1".to_owned()
        }
    );
    assert_eq!(error.to_string(), "the range `3-1` runs backwards");
}

#[test]
fn a_list_is_written_with_runs_as_ranges() {
    assert_eq!(format_cpu_list(&[0, 1, 2, 3]), "0-3");
    assert_eq!(format_cpu_list(&[0, 2]), "0,2");
    assert_eq!(format_cpu_list(&[0, 1, 4, 5, 9]), "0-1,4-5,9");
    assert_eq!(format_cpu_list(&[5]), "5");
    assert_eq!(format_cpu_list(&[]), "");
}

#[test]
fn a_list_written_reads_back_as_the_same_cpus() {
    let cpus = [1, 2, 3, 7, 9, 10];
    assert_eq!(parse_cpu_list(&format_cpu_list(&cpus)).unwrap(), cpus);
}

#[test]
fn fewer_cpus_than_one_node_needs_is_refused() {
    let error = plan(&[4], 1, 2).unwrap_err();

    assert_eq!(
        error,
        CpuPlanError::TooFew {
            needed: 2,
            available: 1
        }
    );
    assert_eq!(
        error.to_string(),
        "a node needs 2 CPUs and the harness may use 1"
    );
    assert_eq!(
        plan(&[], 1, 2),
        Err(CpuPlanError::TooFew {
            needed: 2,
            available: 0
        })
    );
}

#[test]
fn a_run_of_no_node_is_refused() {
    assert_eq!(plan(&[0, 1, 2], 0, 2), Err(CpuPlanError::NoNodes));
}

#[test]
fn exactly_the_cpus_of_one_node_leave_the_load_generator_sharing_them() {
    assert_eq!(
        plan(&[0, 1], 1, 2).unwrap(),
        CpuPlan {
            nodes: vec![vec![0, 1]],
            load_generator: vec![0, 1],
            sharing: Sharing::LoadGenerator,
        }
    );
}

#[test]
fn one_cpu_more_than_a_node_needs_goes_to_the_load_generator() {
    assert_eq!(
        plan(&[0, 1, 2], 1, 2).unwrap(),
        CpuPlan {
            nodes: vec![vec![0, 1]],
            load_generator: vec![2],
            sharing: Sharing::None,
        }
    );
}

#[test]
fn two_nodes_on_exactly_four_cpus_have_two_each_and_the_load_generator_shares() {
    assert_eq!(
        plan(&[0, 1, 2, 3], 2, 2).unwrap(),
        CpuPlan {
            nodes: vec![vec![0, 1], vec![2, 3]],
            load_generator: vec![0, 1, 2, 3],
            sharing: Sharing::LoadGenerator,
        }
    );
}

#[test]
fn two_nodes_on_five_cpus_leave_the_fifth_to_the_load_generator() {
    assert_eq!(
        plan(&[0, 1, 2, 3, 4], 2, 2).unwrap(),
        CpuPlan {
            nodes: vec![vec![0, 1], vec![2, 3]],
            load_generator: vec![4],
            sharing: Sharing::None,
        }
    );
}

#[test]
fn two_nodes_on_three_cpus_share_one_and_the_run_goes_on() {
    assert_eq!(
        plan(&[0, 1, 2], 2, 2).unwrap(),
        CpuPlan {
            nodes: vec![vec![0, 1], vec![0, 2]],
            load_generator: vec![0, 1, 2],
            sharing: Sharing::Nodes,
        }
    );
}

#[test]
fn only_the_cpus_the_harness_may_use_are_given_out() {
    assert_eq!(
        plan(&[2, 3, 6, 9, 10], 2, 2).unwrap(),
        CpuPlan {
            nodes: vec![vec![2, 3], vec![6, 9]],
            load_generator: vec![10],
            sharing: Sharing::None,
        }
    );
}

#[test]
fn the_header_says_who_has_which_cpus_when_none_is_shared() {
    let plan = plan(&[0, 1, 2, 3, 4], 2, 2).unwrap();

    assert_eq!(
        plan.header(),
        "cpu affinity: node 0 on 0-1, node 1 on 2-3, load generator on 4 (no CPU is shared)"
    );
}

#[test]
fn the_header_says_when_the_load_generator_shares_the_cpus_of_the_nodes() {
    let plan = plan(&[0, 1], 1, 2).unwrap();

    assert_eq!(
        plan.header(),
        "cpu affinity: node 0 on 0-1, load generator on 0-1 (the load generator shares the CPUs of the nodes: the machine has no CPU left over)"
    );
}

#[test]
fn the_header_says_when_the_nodes_share_cpus_with_each_other() {
    let plan = plan(&[0, 1, 2], 2, 2).unwrap();

    assert_eq!(
        plan.header(),
        "cpu affinity: node 0 on 0-1, node 1 on 0,2, load generator on 0-2 (the nodes share CPUs with each other and with the load generator: the machine has 3 CPUs for 2 nodes of 2 CPUs)"
    );
}

#[test]
fn a_cpu_max_of_max_is_no_quota() {
    assert_eq!(
        quota_reading_of(Some("max 100000\n")),
        Ok(QuotaReading::Unlimited)
    );
}

#[test]
fn a_cpu_max_with_a_quota_and_a_period_is_read_in_microseconds() {
    assert_eq!(
        quota_reading_of(Some("200000 100000\n")),
        Ok(QuotaReading::Limited {
            quota_us: 200_000,
            period_us: 100_000
        })
    );
}

#[test]
fn a_cpu_max_that_is_not_there_is_an_unreadable_quota() {
    assert_eq!(quota_reading_of(None), Ok(QuotaReading::Unreadable));
}

#[test]
fn a_cpu_max_that_is_not_a_quota_is_refused_with_its_text() {
    for text in [
        "", "max", "x 100000", "200000 y", "0 100000", "200000 0", "1 2 3",
    ] {
        assert_eq!(
            quota_reading_of(Some(text)),
            Err(QuotaError::Malformed(text.to_owned())),
            "{text:?}"
        );
    }
}

fn six_cpus() -> CpuPlan {
    plan(&[0, 1, 2, 3, 4, 5], 1, 2).unwrap()
}

#[test]
fn a_quota_below_the_cpus_the_plan_uses_is_said() {
    let limited = QuotaReading::Limited {
        quota_us: 599_999,
        period_us: 100_000,
    };

    assert_eq!(
        six_cpus().quota_note(&limited),
        Some("the CPU quota of the container (cpu.max 599999 100000) is below the 6 CPUs the plan uses: the nodes and the load generator are limited by time together, whatever their affinity".to_owned())
    );
}

#[test]
fn a_quota_of_exactly_the_cpus_the_plan_uses_is_not_said() {
    let limited = QuotaReading::Limited {
        quota_us: 600_000,
        period_us: 100_000,
    };

    assert_eq!(six_cpus().quota_note(&limited), None);
}

#[test]
fn no_quota_is_not_said() {
    assert_eq!(six_cpus().quota_note(&QuotaReading::Unlimited), None);
}

#[test]
fn a_quota_that_could_not_be_read_is_said() {
    assert_eq!(
        six_cpus().quota_note(&QuotaReading::Unreadable),
        Some("the CPU quota of the container could not be read (no cpu.max): the CPUs may be limited by time as well as by affinity".to_owned())
    );
}

#[test]
fn cpus_shared_by_the_nodes_and_the_load_generator_count_once() {
    let shared = plan(&[0, 1], 2, 2).unwrap();
    let limited = QuotaReading::Limited {
        quota_us: 199_999,
        period_us: 100_000,
    };

    assert_eq!(
        shared.quota_note(&limited),
        Some("the CPU quota of the container (cpu.max 199999 100000) is below the 2 CPUs the plan uses: the nodes and the load generator are limited by time together, whatever their affinity".to_owned())
    );
}
