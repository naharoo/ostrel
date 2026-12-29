use std::time::Duration;

use crate::decomposition::CpuMicros;
use crate::postgres_functions::{FunctionsError, FunctionsReading, lines};
use crate::postgres_reading::Reading;

const BEFORE: &str = "claim_invocations|10|5000|4000\nadmit|10|2000|1500\n";
const AFTER: &str =
    "claim_invocations|110|55000|44000\nadmit|110|22000|16500\nwait_calls|100|3000|3000\n";

#[test]
fn what_the_functions_used_between_two_readings_is_each_functions_difference_the_one_that_began_later_from_zero()
 {
    let before = FunctionsReading::parse(BEFORE).unwrap();
    let after = FunctionsReading::parse(AFTER).unwrap();

    let costs = after.since(&before).unwrap();

    let told: Vec<_> = costs
        .iter()
        .map(|cost| {
            (
                cost.name.as_str(),
                cost.calls,
                cost.total_micros,
                cost.self_micros,
            )
        })
        .collect();
    assert_eq!(
        told,
        vec![
            ("claim_invocations", 100, 50_000, 40_000),
            ("admit", 100, 20_000, 15_000),
            ("wait_calls", 100, 3_000, 3_000),
        ]
    );
}

#[test]
fn a_function_nobody_called_in_the_window_is_not_listed() {
    let reading = FunctionsReading::parse(BEFORE).unwrap();

    assert_eq!(reading.since(&reading).unwrap(), vec![]);
}

#[test]
fn a_row_that_is_not_a_function_with_three_numbers_is_refused() {
    assert_eq!(
        FunctionsReading::parse("admit|1|2\n").unwrap_err(),
        FunctionsError::Columns { got: 3 }
    );
    assert_eq!(
        FunctionsReading::parse("admit|1|x|3\n").unwrap_err(),
        FunctionsError::NotANumber("x".to_owned())
    );
}

#[test]
fn a_counter_that_went_back_says_the_statistics_were_reset() {
    let before = FunctionsReading::parse(AFTER).unwrap();
    let after = FunctionsReading::parse(BEFORE).unwrap();

    assert_eq!(
        after.since(&before).unwrap_err(),
        FunctionsError::WentBack("admit".to_owned())
    );
}

#[test]
fn the_window_is_told_per_call_with_the_functions_the_slowest_first_and_the_commits_that_each_notify()
 {
    let before = Reading::parse("100|0|0|0|0|0|0|10|1000\n", 1_000_000).unwrap();
    let after = Reading::parse("500|0|0|0|0|0|0|410|201000\n", 5_000_000).unwrap();
    let delta = after.since(&before).unwrap();
    let costs = FunctionsReading::parse(AFTER)
        .unwrap()
        .since(&FunctionsReading::parse(BEFORE).unwrap())
        .unwrap();

    let told = lines(
        100,
        Duration::from_secs(2),
        CpuMicros {
            user: 300_000,
            system: 100_000,
        },
        2,
        &delta,
        &costs,
    )
    .unwrap();

    assert_eq!(
        told,
        vec![
            "node cpu: 3.000 ms user + 1.000 ms system per call; 0.20 CPUs of its 2 busy over the 2.000 s window (10%)",
            "postgres cpu: 40.000 ms per call; 2.00 CPUs busy over the window",
            "postgres commits per call: 4.00; every transition calls pg_notify, and a commit that notifies takes the notify-queue lock, whether or not a node listens (ADR 1322)",
            "postgres statements per call: 4.00 (pg_stat_statements)",
            "postgres function claim_invocations: 1.00 per call, 400.0 us of its own time per call, 500.0 us with what it calls",
            "postgres function admit: 1.00 per call, 150.0 us of its own time per call, 200.0 us with what it calls",
            "postgres function wait_calls: 1.00 per call, 30.0 us of its own time per call, 30.0 us with what it calls",
            "postgres functions together: 580.0 us of their own time per call (track_functions counts the functions of the Backend, not the statements between them)",
        ]
    );
}

#[test]
fn a_window_of_no_calls_is_refused() {
    let reading = Reading::parse("0|0|0|0|0|0|0|0|0\n", 0).unwrap();
    let delta = reading.since(&reading).unwrap();

    assert!(
        lines(
            0,
            Duration::from_secs(1),
            CpuMicros { user: 0, system: 0 },
            2,
            &delta,
            &[]
        )
        .is_err()
    );
}
