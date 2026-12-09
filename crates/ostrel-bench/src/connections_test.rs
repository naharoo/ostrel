use crate::connections::{
    Bound, FactsError, Held, OpenFiles, classify, open_files_of_limits, resident_bytes_of_status,
    steps, summary_line,
};
use crate::samples::{Spread, SummaryError, spread_of_counts};

const MIB: u64 = 1024 * 1024;

#[test]
fn the_steps_go_up_by_a_thousand_and_end_at_the_count_asked() {
    assert_eq!(steps(2_500), [1_000, 2_000, 2_500]);
    assert_eq!(steps(20_000).len(), 20);
    assert_eq!(steps(20_000).last(), Some(&20_000));
}

#[test]
fn a_count_asked_at_a_step_boundary_has_no_extra_step() {
    assert_eq!(steps(1_000), [1_000]);
    assert_eq!(steps(2_000), [1_000, 2_000]);
}

#[test]
fn a_count_one_over_a_step_boundary_has_a_step_of_one() {
    assert_eq!(steps(1_001), [1_000, 1_001]);
}

#[test]
fn a_count_under_a_step_is_one_step() {
    assert_eq!(steps(1), [1]);
    assert_eq!(steps(999), [999]);
}

#[test]
fn no_count_has_no_step() {
    assert_eq!(steps(0), Vec::<usize>::new());
}

#[test]
fn the_resident_memory_is_read_from_the_status_in_bytes() {
    let status = "Name:\tostrel\nVmSize:\t 900000 kB\nVmRSS:\t  123456 kB\nThreads:\t9\n";

    assert_eq!(resident_bytes_of_status(status), Ok(123_456 * 1024));
}

#[test]
fn a_status_without_the_resident_line_is_refused() {
    assert_eq!(
        resident_bytes_of_status("Name:\tostrel\n"),
        Err(FactsError::NoResidentLine)
    );
}

#[test]
fn a_resident_line_that_is_not_a_number_of_kb_is_refused() {
    assert_eq!(
        resident_bytes_of_status("VmRSS:\tmuch kB\n"),
        Err(FactsError::BadResidentLine("much kB".to_owned()))
    );
}

#[test]
fn the_open_file_limits_are_read_from_the_limits_text() {
    let limits = "Limit                     Soft Limit           Hard Limit           Units     \n\
Max cpu time              unlimited            unlimited            seconds   \n\
Max open files            20480                1048576              files     \n";

    assert_eq!(
        open_files_of_limits(limits),
        Ok(OpenFiles {
            soft: Some(20_480),
            hard: Some(1_048_576)
        })
    );
}

#[test]
fn an_unlimited_limit_is_none() {
    let limits = "Max open files            unlimited            unlimited            files     \n";

    assert_eq!(
        open_files_of_limits(limits),
        Ok(OpenFiles {
            soft: None,
            hard: None
        })
    );
}

#[test]
fn limits_without_the_open_files_line_are_refused() {
    assert_eq!(
        open_files_of_limits("Max cpu time unlimited unlimited seconds\n"),
        Err(FactsError::NoOpenFilesLine)
    );
}

#[test]
fn an_open_files_line_without_two_limits_is_refused() {
    assert_eq!(
        open_files_of_limits("Max open files            20480\n"),
        Err(FactsError::BadOpenFilesLine(
            "Max open files            20480".to_owned()
        ))
    );
}

#[test]
fn running_out_of_file_descriptors_in_the_harness_is_the_harness_s_bound() {
    let bound = classify(Some(24), "too many open files", 100, Some(20_480));

    assert_eq!(bound, Bound::HarnessFileDescriptors);
    assert_eq!(
        bound.to_string(),
        "the harness ran out of file descriptors: a limit of the harness process, not of the node"
    );
}

#[test]
fn a_full_file_table_of_the_machine_is_the_machine_s_bound() {
    let bound = classify(Some(23), "file table overflow", 100, Some(20_480));

    assert_eq!(bound, Bound::MachineFileTable);
    assert_eq!(
        bound.to_string(),
        "the machine's table of open files is full: a limit of the machine, not of the node"
    );
}

#[test]
fn running_out_of_local_ports_is_the_machine_s_bound() {
    let bound = classify(
        Some(99),
        "cannot assign requested address",
        100,
        Some(20_480),
    );

    assert_eq!(bound, Bound::HarnessPorts);
    assert_eq!(
        bound.to_string(),
        "the harness ran out of local ports to connect from: a limit of the machine, not of the node"
    );
}

#[test]
fn a_node_at_its_file_limit_is_bound_by_the_limit_of_its_process() {
    let bound = classify(None, "stream reset", 20_480, Some(20_480));

    assert_eq!(
        bound,
        Bound::NodeFileDescriptors {
            open: 20_480,
            limit: 20_480
        }
    );
    assert_eq!(
        bound.to_string(),
        "the node holds 20480 of the 20480 files its process may open: a limit set on the process, not a refusal of the node"
    );
}

#[test]
fn a_node_within_sixteen_files_of_its_limit_counts_as_at_it() {
    assert_eq!(
        classify(None, "x", 984, Some(1_000)),
        Bound::NodeFileDescriptors {
            open: 984,
            limit: 1_000
        }
    );
    assert_eq!(
        classify(None, "x", 983, Some(1_000)),
        Bound::Node("x".to_owned())
    );
}

#[test]
fn a_refusal_with_room_left_is_the_node_s_own_and_keeps_its_text() {
    let bound = classify(
        None,
        "the node refused: RESOURCE_EXHAUSTED",
        500,
        Some(20_480),
    );

    assert_eq!(
        bound,
        Bound::Node("the node refused: RESOURCE_EXHAUSTED".to_owned())
    );
    assert_eq!(
        bound.to_string(),
        "the node refused: the node refused: RESOURCE_EXHAUSTED"
    );
}

#[test]
fn a_node_with_no_file_limit_is_never_bound_by_it() {
    assert_eq!(
        classify(None, "x", u64::MAX, None),
        Bound::Node("x".to_owned())
    );
}

#[test]
fn the_error_of_the_harness_wins_over_the_node_s_files() {
    assert_eq!(
        classify(Some(24), "x", 20_480, Some(20_480)),
        Bound::HarnessFileDescriptors
    );
}

#[test]
fn the_median_of_counts_is_the_middle_and_the_mean_rounded_down_for_an_even_count() {
    assert_eq!(
        spread_of_counts(&[30, 10, 20]),
        Ok(Spread {
            median: 20,
            min: 10,
            max: 30
        })
    );
    assert_eq!(
        spread_of_counts(&[1, 4]),
        Ok(Spread {
            median: 2,
            min: 1,
            max: 4
        })
    );
    assert_eq!(spread_of_counts(&[]), Err(SummaryError::NoSamples));
}

fn held(held: usize, resident_mib: u64, bound: Option<Bound>) -> Held {
    Held {
        asked: 20_000,
        held,
        resident_bytes: resident_mib * MIB,
        bound,
    }
}

#[test]
fn runs_that_all_held_the_count_asked_say_nothing_stopped_them() {
    let runs = [
        held(20_000, 800, None),
        held(20_000, 820, None),
        held(20_000, 810, None),
    ];

    assert_eq!(
        summary_line(&runs).unwrap(),
        "connections: asked 20000, held 20000 [20000-20000] over 3 runs, node resident 810.0 MiB [800.0-820.0] at that count; stopped by: nothing, every run held the count asked"
    );
}

#[test]
fn runs_that_stopped_report_the_distinct_bounds_in_the_order_met() {
    let runs = [
        held(10_000, 400, Some(Bound::HarnessFileDescriptors)),
        held(12_000, 500, Some(Bound::HarnessFileDescriptors)),
        held(20_000, 900, None),
        held(11_000, 450, Some(Bound::HarnessPorts)),
    ];

    assert_eq!(
        summary_line(&runs).unwrap(),
        "connections: asked 20000, held 11500 [10000-20000] over 4 runs, node resident 475.0 MiB [400.0-900.0] at that count; stopped by: the harness ran out of file descriptors: a limit of the harness process, not of the node; the harness ran out of local ports to connect from: a limit of the machine, not of the node"
    );
}

#[test]
fn no_runs_have_no_summary() {
    assert_eq!(summary_line(&[]), Err(SummaryError::NoSamples));
}
