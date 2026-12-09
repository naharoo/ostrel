use ostrel_proto::ostrel::gateway::v1::{CallState, OutcomeCode};

use crate::connections::{
    Bound, FactsError, Held, Lost, OpenFiles, Standing, StreamLook, capacity_line, classify,
    open_files_of_limits, resident_bytes_of_status, responder_capacities, standing_of, steps,
    tally,
};
use crate::refusal::Refused;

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

fn refused(os_error: Option<i32>, text: &str) -> Refused {
    Refused {
        os_error,
        unauthenticated: false,
        text: text.to_owned(),
    }
}

fn refused_token(text: &str) -> Refused {
    Refused {
        os_error: None,
        unauthenticated: true,
        text: text.to_owned(),
    }
}

#[test]
fn running_out_of_file_descriptors_in_the_harness_is_the_harness_s_bound() {
    let bound = classify(&refused(Some(24), "too many open files"), 100, Some(20_480));

    assert_eq!(bound, Bound::HarnessFileDescriptors);
    assert_eq!(
        bound.to_string(),
        "the harness ran out of file descriptors: a limit of the harness process, not of the node"
    );
}

#[test]
fn a_full_file_table_of_the_machine_is_the_machine_s_bound() {
    let bound = classify(&refused(Some(23), "file table overflow"), 100, Some(20_480));

    assert_eq!(bound, Bound::MachineFileTable);
    assert_eq!(
        bound.to_string(),
        "the machine's table of open files is full: a limit of the machine, not of the node"
    );
}

#[test]
fn running_out_of_local_ports_is_the_machine_s_bound() {
    let bound = classify(
        &refused(Some(99), "cannot assign requested address"),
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
    let bound = classify(&refused(None, "stream reset"), 20_480, Some(20_480));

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
        classify(&refused(None, "x"), 984, Some(1_000)),
        Bound::NodeFileDescriptors {
            open: 984,
            limit: 1_000
        }
    );
    assert_eq!(
        classify(&refused(None, "x"), 983, Some(1_000)),
        Bound::Node("x".to_owned())
    );
}

#[test]
fn a_refusal_with_room_left_is_the_node_s_own_and_keeps_its_text() {
    let bound = classify(
        &refused(None, "the gateway answered RESOURCE_EXHAUSTED"),
        500,
        Some(20_480),
    );

    assert_eq!(
        bound,
        Bound::Node("the gateway answered RESOURCE_EXHAUSTED".to_owned())
    );
    assert_eq!(
        bound.to_string(),
        "the node refused: the gateway answered RESOURCE_EXHAUSTED"
    );
}

#[test]
fn a_node_with_no_file_limit_is_never_bound_by_it() {
    assert_eq!(
        classify(&refused(None, "x"), u64::MAX, None),
        Bound::Node("x".to_owned())
    );
}

#[test]
fn the_error_of_the_harness_wins_over_the_node_s_files() {
    assert_eq!(
        classify(&refused(Some(24), "x"), 20_480, Some(20_480)),
        Bound::HarnessFileDescriptors
    );
}

#[test]
fn a_refusal_of_the_token_the_harness_holds_is_the_harness_s_bound() {
    let bound = classify(
        &refused_token("the gateway answered unauthenticated"),
        100,
        Some(20_480),
    );

    assert_eq!(bound, Bound::HarnessToken);
    assert_eq!(
        bound.to_string(),
        "the node answered UNAUTHENTICATED to the access token the harness presented: the harness's own token, not a refusal of the node"
    );
}

#[test]
fn the_error_of_the_operating_system_wins_over_an_authentication_refusal() {
    let both = Refused {
        os_error: Some(99),
        unauthenticated: true,
        text: "x".to_owned(),
    };

    assert_eq!(classify(&both, 100, Some(20_480)), Bound::HarnessPorts);
}

#[test]
fn an_authentication_refusal_wins_over_the_node_s_files() {
    assert_eq!(
        classify(&refused_token("x"), 20_480, Some(20_480)),
        Bound::HarnessToken
    );
}

fn held(held: usize, resident_mib: u64, bound: Option<Bound>) -> Held {
    Held {
        asked: 20_000,
        opened: held,
        held,
        lost: Vec::new(),
        resident_bytes: resident_mib * MIB,
        bound,
    }
}

fn lost(reason: &str, count: usize) -> Lost {
    Lost {
        reason: reason.to_owned(),
        count,
    }
}

#[test]
fn a_run_that_held_the_count_asked_says_nothing_stopped_it() {
    assert_eq!(
        capacity_line(&held(20_000, 810, None)),
        "connections: asked 20000, held 20000, node resident 810.0 MiB at that count; measured once, as a capacity and not a latency, so it has no spread; stopped by: nothing, the count asked was held"
    );
}

#[test]
fn a_run_that_stopped_says_what_bounded_it() {
    assert_eq!(
        capacity_line(&held(11_000, 450, Some(Bound::HarnessPorts))),
        "connections: asked 20000, held 11000, node resident 450.0 MiB at that count; measured once, as a capacity and not a latency, so it has no spread; stopped by: the harness ran out of local ports to connect from: a limit of the machine, not of the node"
    );
}

#[test]
fn a_run_that_lost_calls_before_the_memory_was_read_tells_how_many_and_with_what() {
    let run = Held {
        opened: 20_000,
        held: 19_990,
        lost: vec![lost("OVERLOADED", 7), lost("stream closed", 3)],
        ..held(0, 810, None)
    };

    assert_eq!(
        capacity_line(&run),
        "connections: asked 20000, held 19990 of 20000 opened (10 lost: OVERLOADED 7, stream closed 3), node resident 810.0 MiB at that count; measured once, as a capacity and not a latency, so it has no spread; stopped by: nothing refused an open: 20000 of 20000 were opened and 19990 stayed live"
    );
}

#[test]
fn a_run_that_lost_one_call_says_so_in_the_same_words() {
    let run = Held {
        opened: 11,
        held: 10,
        lost: vec![lost("OVERLOADED", 1)],
        ..held(0, 5, Some(Bound::Node("x".to_owned())))
    };

    assert_eq!(
        capacity_line(&run),
        "connections: asked 20000, held 10 of 11 opened (1 lost: OVERLOADED 1), node resident 5.0 MiB at that count; measured once, as a capacity and not a latency, so it has no spread; stopped by: the node refused: x"
    );
}

#[test]
fn a_call_the_node_still_runs_with_a_quiet_stream_is_open() {
    for state in [
        CallState::Admitted,
        CallState::Waiting,
        CallState::Queued,
        CallState::Running,
        CallState::Backoff,
    ] {
        assert_eq!(
            standing_of(state, OutcomeCode::Unspecified, &StreamLook::Open),
            Standing::Open,
            "{state:?}"
        );
    }
}

#[test]
fn a_call_the_node_completed_ended_with_its_outcome_even_if_the_stream_is_quiet() {
    assert_eq!(
        standing_of(
            CallState::Completed,
            OutcomeCode::Overloaded,
            &StreamLook::Open
        ),
        Standing::Ended("OVERLOADED".to_owned())
    );
}

#[test]
fn what_the_node_says_of_the_call_wins_over_what_the_stream_shows() {
    assert_eq!(
        standing_of(
            CallState::Completed,
            OutcomeCode::Overloaded,
            &StreamLook::Final("OK".to_owned())
        ),
        Standing::Ended("OVERLOADED".to_owned())
    );
}

#[test]
fn a_running_call_whose_stream_delivered_its_final_frame_ended_with_that_outcome() {
    assert_eq!(
        standing_of(
            CallState::Running,
            OutcomeCode::Unspecified,
            &StreamLook::Final("RESPONDER_LOST".to_owned())
        ),
        Standing::Ended("RESPONDER_LOST".to_owned())
    );
}

#[test]
fn a_running_call_whose_stream_closed_ended_with_a_closed_stream() {
    assert_eq!(
        standing_of(
            CallState::Running,
            OutcomeCode::Unspecified,
            &StreamLook::Closed
        ),
        Standing::Ended("stream closed".to_owned())
    );
}

#[test]
fn a_running_call_whose_stream_failed_ended_with_what_the_stream_said() {
    assert_eq!(
        standing_of(
            CallState::Running,
            OutcomeCode::Unspecified,
            &StreamLook::Failed("the gateway answered unavailable".to_owned())
        ),
        Standing::Ended("stream failed: the gateway answered unavailable".to_owned())
    );
}

#[test]
fn a_call_the_node_gave_no_state_is_not_counted_as_open() {
    assert_eq!(
        standing_of(
            CallState::Unspecified,
            OutcomeCode::Unspecified,
            &StreamLook::Open
        ),
        Standing::Ended("the node reported no state".to_owned())
    );
}

#[test]
fn the_calls_still_open_are_counted_and_the_others_are_told_by_reason_in_order() {
    let standings = [
        Standing::Open,
        Standing::Ended("stream closed".to_owned()),
        Standing::Ended("OVERLOADED".to_owned()),
        Standing::Open,
        Standing::Ended("stream closed".to_owned()),
        Standing::Ended("stream closed".to_owned()),
    ];

    assert_eq!(
        tally(&standings),
        (2, vec![lost("OVERLOADED", 1), lost("stream closed", 3)])
    );
}

#[test]
fn no_call_is_no_open_call_and_nothing_lost() {
    assert_eq!(tally(&[]), (0, Vec::new()));
}

#[test]
fn a_count_that_fits_one_session_needs_one_responder_of_that_capacity() {
    assert_eq!(responder_capacities(1), [1]);
    assert_eq!(responder_capacities(1_024), [1_024]);
}

#[test]
fn a_count_one_over_a_session_needs_a_second_responder_of_one() {
    assert_eq!(responder_capacities(1_025), [1_024, 1]);
}

#[test]
fn the_responders_for_the_count_of_the_brief_hold_exactly_that_count() {
    let capacities = responder_capacities(20_000);

    assert_eq!(capacities.len(), 20);
    assert_eq!(capacities.first(), Some(&1_024));
    assert_eq!(capacities.last(), Some(&544));
    assert_eq!(
        capacities
            .iter()
            .map(|capacity| usize::try_from(*capacity).unwrap())
            .sum::<usize>(),
        20_000
    );
}

#[test]
fn no_count_needs_no_responder() {
    assert_eq!(responder_capacities(0), Vec::<u32>::new());
}

#[test]
fn a_run_with_no_bound_that_held_fewer_than_asked_does_not_say_the_count_was_held() {
    let run = Held {
        opened: 20_000,
        held: 1_140,
        lost: vec![lost("DEADLINE_EXCEEDED", 18_860)],
        ..held(0, 911, None)
    };

    assert_eq!(
        capacity_line(&run),
        "connections: asked 20000, held 1140 of 20000 opened (18860 lost: DEADLINE_EXCEEDED 18860), node resident 911.0 MiB at that count; measured once, as a capacity and not a latency, so it has no spread; stopped by: nothing refused an open: 20000 of 20000 were opened and 1140 stayed live"
    );
}
