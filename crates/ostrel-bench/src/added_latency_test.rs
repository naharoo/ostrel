use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ostrel_e2e::gates::Gates;
use ostrel_e2e::warehouse::{Warehouse, timed_order_id};
use tokio::time::{Instant, sleep};

use super::{
    AddedLatencyError, UNARY_IN_FLIGHT, added_latencies, added_latency, handled_of, handler_times,
    names, storm_in_flight,
};

fn ms(milliseconds: u64) -> Duration {
    Duration::from_millis(milliseconds)
}

fn lines(of: &[&str]) -> Vec<String> {
    of.iter().map(|line| (*line).to_owned()).collect()
}

#[test]
fn the_added_latency_is_the_time_of_the_call_less_the_time_of_its_handler() {
    assert_eq!(added_latency(ms(10), ms(7)).unwrap(), ms(3));
    assert_eq!(added_latency(ms(7), ms(7)).unwrap(), Duration::ZERO);
    assert_eq!(
        added_latency(Duration::from_nanos(1_000_001), Duration::from_nanos(1)).unwrap(),
        Duration::from_nanos(1_000_000)
    );
}

#[test]
fn a_call_that_took_less_than_its_handler_is_an_error_and_is_not_clamped_to_zero() {
    let error = added_latency(ms(6), ms(7)).unwrap_err();

    assert_eq!(
        error,
        AddedLatencyError::NegativeAddedLatency {
            call: ms(6),
            handler: ms(7)
        }
    );
    assert_eq!(
        error.to_string(),
        "the call took 6ms, less than the 7ms its handler took: the added latency is negative and is not clamped"
    );
}

#[test]
fn a_handled_line_gives_the_order_and_the_nanoseconds_the_handler_took() {
    assert_eq!(
        handled_of("handled timed:serial-3 7000000").unwrap(),
        ("timed:serial-3".to_owned(), Duration::from_nanos(7_000_000))
    );
    assert_eq!(
        handled_of("handled timed:a 0").unwrap(),
        ("timed:a".to_owned(), Duration::ZERO)
    );
}

#[test]
fn a_line_that_is_no_handler_time_is_refused_naming_the_line() {
    for line in [
        "started timed:a",
        "handled timed:a",
        "handled timed:a soon",
        "handled timed:a 7 @group",
        "handled timed:a -7",
        "handled",
        "",
    ] {
        let error = handled_of(line).unwrap_err();

        assert_eq!(
            error,
            AddedLatencyError::NotHandled(line.to_owned()),
            "{line:?}"
        );
    }
    assert_eq!(
        AddedLatencyError::NotHandled("handled timed:a soon".to_owned()).to_string(),
        "`handled timed:a soon` is not a handler time: expected `handled <order id> <nanoseconds>`"
    );
}

#[test]
fn the_handler_times_are_kept_by_order_and_a_second_report_of_one_order_is_an_error() {
    let times = handler_times(&lines(&["handled timed:a 10", "handled timed:b 20"])).unwrap();

    assert_eq!(
        times,
        BTreeMap::from([
            ("timed:a".to_owned(), Duration::from_nanos(10)),
            ("timed:b".to_owned(), Duration::from_nanos(20)),
        ])
    );
    let twice = handler_times(&lines(&["handled timed:a 10", "handled timed:a 11"])).unwrap_err();
    assert_eq!(twice, AddedLatencyError::Twice("timed:a".to_owned()));
    assert_eq!(
        twice.to_string(),
        "the Responder reported the handler time of `timed:a` twice"
    );
}

#[test]
fn each_call_is_given_the_latency_its_own_handler_did_not_account_for_and_extra_reports_are_ignored()
 {
    let times = handler_times(&lines(&[
        "handled timed:a 4000000",
        "handled timed:b 1000000",
        "handled timed:warm 9000000",
    ]))
    .unwrap();

    let added = added_latencies(
        &[
            ("timed:b".to_owned(), ms(3)),
            ("timed:a".to_owned(), ms(10)),
        ],
        &times,
    )
    .unwrap();

    assert_eq!(added, [ms(2), ms(6)]);
}

#[test]
fn a_call_whose_handler_reported_no_time_is_an_error_naming_its_order() {
    let times = handler_times(&lines(&["handled timed:a 4000000"])).unwrap();

    let error = added_latencies(&[("timed:lost".to_owned(), ms(3))], &times).unwrap_err();

    assert_eq!(
        error,
        AddedLatencyError::NoHandlerTime("timed:lost".to_owned())
    );
    assert_eq!(
        error.to_string(),
        "the Responder reported no handler time for `timed:lost`"
    );
}

#[test]
fn one_call_with_a_negative_added_latency_fails_the_whole_row() {
    let times = handler_times(&lines(&[
        "handled timed:a 4000000",
        "handled timed:b 9000000",
    ]))
    .unwrap();

    let error = added_latencies(
        &[("timed:a".to_owned(), ms(5)), ("timed:b".to_owned(), ms(5))],
        &times,
    )
    .unwrap_err();

    assert_eq!(
        error,
        AddedLatencyError::NegativeAddedLatency {
            call: ms(5),
            handler: ms(9)
        }
    );
}

#[tokio::test(start_paused = true)]
async fn on_a_responder_that_sleeps_a_known_time_the_added_latency_is_the_call_less_that_time() {
    let said = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&said);
    let warehouse = Warehouse {
        group: "bench".to_owned(),
        gates: Gates::default(),
        report: Arc::new(move |event, order_id| {
            sink.lock().unwrap().push(format!("{event} {order_id}"));
        }),
    };
    let order = timed_order_id("serial-0");

    let began = Instant::now();
    sleep(ms(1)).await;
    warehouse.timed(&order, sleep(ms(7))).await;
    sleep(ms(2)).await;
    let call = began.elapsed();

    let handled = handler_times(&said.lock().unwrap()).unwrap();
    assert_eq!(call, ms(10));
    assert_eq!(handled.get(&order), Some(&ms(7)));
    assert_eq!(
        added_latencies(&[(order, call)], &handled).unwrap(),
        [ms(3)]
    );
}

#[test]
fn unary_is_measured_at_one_sixty_four_and_two_hundred_fifty_six_in_flight() {
    assert_eq!(UNARY_IN_FLIGHT, [1, 64, 256]);
}

#[test]
fn each_unary_row_has_an_added_latency_row_beside_it_named_for_the_same_calls_in_flight() {
    assert_eq!(
        names(1),
        (
            "unary call, 1 in flight".to_owned(),
            "unary added latency, 1 in flight".to_owned()
        )
    );
    assert_eq!(
        names(256),
        (
            "unary call, 256 in flight".to_owned(),
            "unary added latency, 256 in flight".to_owned()
        )
    );
}

#[test]
fn the_storm_runs_at_the_default_calls_in_flight_unless_the_environment_names_another_number() {
    assert_eq!(storm_in_flight(None, 64), Ok(64));
    assert_eq!(storm_in_flight(Some("1"), 64), Ok(1));
    assert_eq!(storm_in_flight(Some("256"), 64), Ok(256));
}

#[test]
fn a_storm_in_flight_that_is_zero_or_not_a_number_is_refused_with_what_was_asked() {
    assert_eq!(
        storm_in_flight(Some("0"), 64),
        Err("OSTREL_BENCH_STORM_IN_FLIGHT is `0`: at least one call must be in flight".to_owned())
    );
    assert_eq!(
        storm_in_flight(Some("many"), 64),
        Err("OSTREL_BENCH_STORM_IN_FLIGHT is `many`, which is not a number".to_owned())
    );
}
