use std::num::NonZeroUsize;
use std::ops::Range;
use std::time::Duration;

use ostrel_config::CapsConfig;
use ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode;

use crate::connections::{
    BATCH, Bound, FactsError, HELD_CALL_TIMEOUT, Held, Lost, OpenFiles, SETTLE_HORIZON, StreamRead,
    Tally, Verdict, arrivals_line, batches, capacity_line, classify, limits_line,
    open_files_of_limits, resident_bytes_of_status, responder_capacities, tally, token_refresh_due,
    verdict_of, verdicts_of_reads,
};
use crate::refusal::Refused;

const MIB: u64 = 1024 * 1024;

fn range(start: usize, end: usize) -> Range<usize> {
    start..end
}

fn size(count: usize) -> NonZeroUsize {
    NonZeroUsize::new(count).unwrap()
}

#[test]
fn the_opens_are_split_into_batches_of_a_fixed_size_ending_at_the_count_asked() {
    assert_eq!(batches(250, size(100)), [0..100, 100..200, 200..250]);
}

#[test]
fn a_count_asked_at_a_batch_boundary_has_no_extra_batch() {
    assert_eq!(batches(200, size(100)), [0..100, 100..200]);
}

#[test]
fn a_count_one_over_a_batch_boundary_has_a_batch_of_one() {
    assert_eq!(batches(201, size(100)), [0..100, 100..200, 200..201]);
}

#[test]
fn a_count_under_a_batch_is_one_batch() {
    assert_eq!(batches(1, size(100)), [range(0, 1)]);
    assert_eq!(batches(99, size(100)), [range(0, 99)]);
}

#[test]
fn no_count_has_no_batch() {
    assert_eq!(batches(0, size(100)), Vec::<Range<usize>>::new());
}

#[test]
fn a_batch_of_one_opens_one_connection_at_a_time() {
    assert_eq!(batches(3, size(1)), [0..1, 1..2, 2..3]);
}

#[test]
fn the_batches_of_the_count_of_the_brief_cover_it_once_without_a_gap() {
    let all = batches(20_000, BATCH);

    assert_eq!(all.first().map(|batch| batch.start), Some(0));
    assert_eq!(all.last().map(|batch| batch.end), Some(20_000));
    assert!(all.windows(2).all(|pair| pair[0].end == pair[1].start));
    assert!(all.iter().all(|batch| batch.len() <= BATCH.get()));
}

const LIFE: Duration = Duration::from_mins(15);

#[test]
fn a_token_just_under_half_its_life_is_not_refreshed() {
    assert!(!token_refresh_due(
        Duration::from_secs(450) - Duration::from_nanos(1),
        LIFE
    ));
}

#[test]
fn a_token_at_half_its_life_is_refreshed() {
    assert!(token_refresh_due(Duration::from_secs(450), LIFE));
}

#[test]
fn a_token_past_half_its_life_is_refreshed() {
    assert!(token_refresh_due(
        Duration::from_secs(450) + Duration::from_nanos(1),
        LIFE
    ));
    assert!(token_refresh_due(LIFE, LIFE));
}

#[test]
fn a_new_token_is_not_refreshed() {
    assert!(!token_refresh_due(Duration::ZERO, LIFE));
}

#[test]
fn half_of_an_odd_life_is_not_rounded_down() {
    let life = Duration::from_nanos(3);

    assert!(!token_refresh_due(Duration::from_nanos(1), life));
    assert!(token_refresh_due(Duration::from_nanos(2), life));
}

#[test]
fn an_age_too_long_to_double_is_refreshed() {
    assert!(token_refresh_due(Duration::MAX, LIFE));
}

#[test]
fn the_deadline_of_a_held_call_is_not_under_the_longest_run_and_within_the_node_s_cap() {
    let longest_run = Duration::from_hours(1);
    let cap = Duration::from(CapsConfig::default().max_timeout);

    assert!(HELD_CALL_TIMEOUT >= longest_run);
    assert!(HELD_CALL_TIMEOUT <= cap);
}

#[test]
fn the_deadline_of_a_held_call_is_the_longest_the_dedup_window_of_the_contracts_allows() {
    assert_eq!(HELD_CALL_TIMEOUT, Duration::from_hours(1));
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
        unconfirmed: 0,
        resident_before_bytes: 0,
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
        "connections: asked 20000, held 20000, node resident 0.0 MiB before the first open, 810.0 MiB at the memory read, a difference of +810.0 MiB, +41.5 KiB per held connection; measured once, as a capacity and not a latency, so it has no spread; stopped by: nothing, the count asked was held"
    );
}

#[test]
fn a_run_that_stopped_says_what_bounded_it() {
    assert_eq!(
        capacity_line(&held(11_000, 450, Some(Bound::HarnessPorts))),
        "connections: asked 20000, held 11000, node resident 0.0 MiB before the first open, 450.0 MiB at the memory read, a difference of +450.0 MiB, +41.9 KiB per held connection; measured once, as a capacity and not a latency, so it has no spread; stopped by: the harness ran out of local ports to connect from: a limit of the machine, not of the node"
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
        "connections: asked 20000, held 19990 of 20000 opened (10 lost: OVERLOADED 7, stream closed 3), node resident 0.0 MiB before the first open, 810.0 MiB at the memory read, a difference of +810.0 MiB, +41.5 KiB per held connection; measured once, as a capacity and not a latency, so it has no spread; stopped by: nothing refused an open: 20000 of 20000 were opened and 19990 stayed live"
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
        "connections: asked 20000, held 10 of 11 opened (1 lost: OVERLOADED 1), node resident 0.0 MiB before the first open, 5.0 MiB at the memory read, a difference of +5.0 MiB, +512.0 KiB per held connection; measured once, as a capacity and not a latency, so it has no spread; stopped by: the node refused: x"
    );
}

#[test]
fn a_stream_that_delivers_the_ok_result_after_the_release_was_held() {
    assert_eq!(
        verdict_of(&StreamRead::Final(OutcomeCode::Ok)),
        Verdict::Held
    );
}

#[test]
fn a_stream_that_delivers_any_other_outcome_lost_its_call_with_that_outcome() {
    for (code, name) in [
        (OutcomeCode::Overloaded, "OVERLOADED"),
        (OutcomeCode::DeadlineExceeded, "DEADLINE_EXCEEDED"),
        (OutcomeCode::ResponderLost, "RESPONDER_LOST"),
        (OutcomeCode::AppError, "APP_ERROR"),
        (OutcomeCode::Unspecified, "OUTCOME_CODE_UNSPECIFIED"),
    ] {
        assert_eq!(
            verdict_of(&StreamRead::Final(code)),
            Verdict::Lost(name.to_owned()),
            "{name}"
        );
    }
}

#[test]
fn a_stream_that_ended_without_a_result_lost_its_call_with_a_closed_stream() {
    assert_eq!(
        verdict_of(&StreamRead::Closed),
        Verdict::Lost("stream closed before its result".to_owned())
    );
}

#[test]
fn a_stream_that_failed_lost_its_call_with_what_the_stream_said() {
    assert_eq!(
        verdict_of(&StreamRead::Failed(
            "the gateway answered unavailable".to_owned()
        )),
        Verdict::Lost("stream failed: the gateway answered unavailable".to_owned())
    );
}

#[test]
fn a_stream_that_said_nothing_within_the_bound_is_unconfirmed_and_not_lost() {
    assert_eq!(verdict_of(&StreamRead::Silent), Verdict::Unconfirmed);
}

#[test]
fn the_verdicts_are_counted_with_the_lost_told_by_reason_in_order_and_the_unconfirmed_apart() {
    let verdicts = [
        Verdict::Held,
        Verdict::Lost("stream closed before its result".to_owned()),
        Verdict::Unconfirmed,
        Verdict::Lost("OVERLOADED".to_owned()),
        Verdict::Held,
        Verdict::Lost("stream closed before its result".to_owned()),
        Verdict::Unconfirmed,
        Verdict::Lost("stream closed before its result".to_owned()),
    ];

    assert_eq!(
        tally(&verdicts),
        Tally {
            held: 2,
            lost: vec![
                lost("OVERLOADED", 1),
                lost("stream closed before its result", 3)
            ],
            unconfirmed: 2,
        }
    );
}

#[test]
fn no_stream_is_nothing_held_lost_or_unconfirmed() {
    assert_eq!(
        tally(&[]),
        Tally {
            held: 0,
            lost: Vec::new(),
            unconfirmed: 0
        }
    );
}

#[test]
fn a_run_with_unconfirmed_calls_tells_them_apart_from_the_lost() {
    let run = Held {
        opened: 20_000,
        held: 19_985,
        lost: vec![
            lost("OVERLOADED", 7),
            lost("stream closed before its result", 3),
        ],
        unconfirmed: 5,
        ..held(0, 810, None)
    };

    assert_eq!(
        capacity_line(&run),
        "connections: asked 20000, held 19985 of 20000 opened (10 lost: OVERLOADED 7, stream closed before its result 3; 5 unconfirmed), node resident 0.0 MiB before the first open, 810.0 MiB at the memory read, a difference of +810.0 MiB, +41.5 KiB per held connection; measured once, as a capacity and not a latency, so it has no spread; stopped by: nothing refused an open: 20000 of 20000 were opened and 19985 stayed live"
    );
}

#[test]
fn a_run_with_only_unconfirmed_calls_says_only_that() {
    let run = Held {
        opened: 3,
        held: 2,
        unconfirmed: 1,
        ..held(0, 5, Some(Bound::HarnessToken))
    };

    assert_eq!(
        capacity_line(&run),
        "connections: asked 20000, held 2 of 3 opened (1 unconfirmed), node resident 0.0 MiB before the first open, 5.0 MiB at the memory read, a difference of +5.0 MiB, +2560.0 KiB per held connection; measured once, as a capacity and not a latency, so it has no spread; stopped by: the node answered UNAUTHENTICATED to the access token the harness presented: the harness's own token, not a refusal of the node"
    );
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
        "connections: asked 20000, held 1140 of 20000 opened (18860 lost: DEADLINE_EXCEEDED 18860), node resident 0.0 MiB before the first open, 911.0 MiB at the memory read, a difference of +911.0 MiB, +818.3 KiB per held connection; measured once, as a capacity and not a latency, so it has no spread; stopped by: nothing refused an open: 20000 of 20000 were opened and 1140 stayed live"
    );
}

fn resident(before_mib: u64, after_mib: u64, held_count: usize) -> Held {
    Held {
        resident_before_bytes: before_mib * MIB,
        ..held(held_count, after_mib, None)
    }
}

fn resident_part(run: &Held) -> String {
    let line = capacity_line(run);
    let start = line.find("node resident").unwrap();
    let end = line.find("; measured once").unwrap();
    line.get(start..end).unwrap().to_owned()
}

#[test]
fn the_resident_memory_is_told_before_the_first_open_and_at_the_read_with_the_difference_per_held_connection()
 {
    assert_eq!(
        resident_part(&resident(100, 910, 20_000)),
        "node resident 100.0 MiB before the first open, 910.0 MiB at the memory read, a difference of +810.0 MiB, +41.5 KiB per held connection"
    );
}

#[test]
fn the_difference_per_held_connection_is_in_kib_of_the_held_and_not_of_the_asked() {
    assert_eq!(
        resident_part(&resident(50, 70, 2_000)),
        "node resident 50.0 MiB before the first open, 70.0 MiB at the memory read, a difference of +20.0 MiB, +10.2 KiB per held connection"
    );
}

#[test]
fn a_node_that_read_smaller_after_the_opens_tells_a_negative_difference() {
    assert_eq!(
        resident_part(&resident(100, 90, 10)),
        "node resident 100.0 MiB before the first open, 90.0 MiB at the memory read, a difference of -10.0 MiB, -1024.0 KiB per held connection"
    );
}

#[test]
fn a_run_that_held_nothing_has_no_difference_to_divide() {
    assert_eq!(
        resident_part(&resident(100, 130, 0)),
        "node resident 100.0 MiB before the first open, 130.0 MiB at the memory read, a difference of +30.0 MiB, none held to divide it by"
    );
}

#[test]
fn the_descriptor_limits_of_the_harness_and_of_the_node_are_told_with_where_they_were_read() {
    let harness = OpenFiles {
        soft: Some(20_480),
        hard: Some(1_048_576),
    };
    let node = OpenFiles {
        soft: None,
        hard: Some(4_096),
    };

    assert_eq!(
        limits_line(harness, node, 4_242),
        "open files limits, soft/hard: harness 20480/1048576 (read from /proc/self/limits), node unlimited/4096 (read from /proc/4242/limits)"
    );
}

#[test]
fn an_arrivals_line_tells_the_seconds_since_the_release_and_the_results_delivered_of_those_asked() {
    assert_eq!(
        arrivals_line(Duration::from_millis(15_500), 9_843, 20_000),
        "15.5 s after the release: 9843 of 20000 held calls delivered their result"
    );
}

#[test]
fn an_arrivals_line_before_any_result_tells_zero() {
    assert_eq!(
        arrivals_line(Duration::ZERO, 0, 2_000),
        "0.0 s after the release: 0 of 2000 held calls delivered their result"
    );
}

const HORIZON: Duration = Duration::from_secs(10);
const CAP: Duration = Duration::from_secs(25);

async fn delivering_after(seconds: u64) -> StreamRead {
    tokio::time::sleep(Duration::from_secs(seconds)).await;
    StreamRead::Final(OutcomeCode::Ok)
}

async fn never_delivering() -> StreamRead {
    std::future::pending().await
}

type Read = std::pin::Pin<Box<dyn Future<Output = StreamRead> + Send>>;

fn after(seconds: u64) -> Read {
    Box::pin(delivering_after(seconds))
}

fn silent() -> Read {
    Box::pin(never_delivering())
}

async fn closed_after(reads: Vec<Read>, horizon: Duration, cap: Duration) -> (Tally, Duration) {
    let began = tokio::time::Instant::now();
    let verdicts = verdicts_of_reads(reads, horizon, cap).await.unwrap();
    (tally(&verdicts), began.elapsed())
}

#[tokio::test(start_paused = true)]
async fn a_wait_whose_streams_all_deliver_closes_at_the_last_verdict_and_not_at_a_bound() {
    let (told, elapsed) = closed_after(vec![after(3), after(7), after(5)], HORIZON, CAP).await;

    assert_eq!((told.held, told.unconfirmed), (3, 0));
    assert_eq!(elapsed, Duration::from_secs(7));
}

#[tokio::test(start_paused = true)]
async fn a_wait_with_a_silent_stream_closes_one_horizon_after_the_last_verdict_with_it_unconfirmed()
{
    let (told, elapsed) = closed_after(vec![after(3), silent(), after(5)], HORIZON, CAP).await;

    assert_eq!((told.held, told.unconfirmed), (2, 1));
    assert_eq!(elapsed, Duration::from_secs(5) + HORIZON);
}

#[tokio::test(start_paused = true)]
async fn a_verdict_inside_the_horizon_moves_the_close_to_a_horizon_after_it() {
    let late = 5 + HORIZON.as_secs() - 1;
    let (told, elapsed) = closed_after(
        vec![after(5), after(late), silent()],
        HORIZON,
        CAP + HORIZON,
    )
    .await;

    assert_eq!((told.held, told.unconfirmed), (2, 1));
    assert_eq!(elapsed, Duration::from_secs(late) + HORIZON);
}

#[tokio::test(start_paused = true)]
async fn a_verdict_after_the_horizon_is_not_waited_for() {
    let too_late = 5 + HORIZON.as_secs() + 1;
    let (told, elapsed) =
        closed_after(vec![after(5), after(too_late)], HORIZON, CAP + HORIZON).await;

    assert_eq!((told.held, told.unconfirmed), (1, 1));
    assert_eq!(elapsed, Duration::from_secs(5) + HORIZON);
}

#[tokio::test(start_paused = true)]
async fn verdicts_that_keep_coming_are_cut_at_the_bound_with_what_is_left_unconfirmed() {
    let (told, elapsed) = closed_after(
        vec![after(8), after(16), after(24), after(32)],
        HORIZON,
        CAP,
    )
    .await;

    assert_eq!((told.held, told.unconfirmed), (3, 1));
    assert_eq!(elapsed, CAP);
}

#[tokio::test(start_paused = true)]
async fn a_wait_with_a_silent_stream_and_no_verdict_at_all_closes_one_horizon_after_it_began() {
    let (told, elapsed) = closed_after(vec![silent(), silent()], HORIZON, CAP).await;

    assert_eq!((told.held, told.unconfirmed), (0, 2));
    assert_eq!(elapsed, HORIZON);
}

#[tokio::test(start_paused = true)]
async fn a_lost_call_is_a_verdict_that_counts_toward_the_settling() {
    let reads: Vec<Read> = vec![Box::pin(async { StreamRead::Closed }), silent()];
    let (told, elapsed) = closed_after(reads, HORIZON, CAP).await;

    assert_eq!((told.held, told.unconfirmed, told.lost.len()), (0, 1, 1));
    assert_eq!(elapsed, HORIZON);
}

#[tokio::test(start_paused = true)]
async fn a_wait_with_no_streams_closes_at_once() {
    let (told, elapsed) = closed_after(Vec::new(), HORIZON, CAP).await;

    assert_eq!((told.held, told.unconfirmed), (0, 0));
    assert_eq!(elapsed, Duration::ZERO);
}

#[test]
fn the_settle_horizon_is_inside_the_bound_the_results_are_waited_for() {
    assert!(SETTLE_HORIZON < Duration::from_mins(40));
}
