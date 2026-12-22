use std::time::Duration;

use super::{QuietError, in_flight_of, until_quiet};

const NO_PACE: Duration = Duration::ZERO;

fn text(lines: &[&str]) -> String {
    lines.join("\n") + "\n"
}

#[test]
fn the_calls_in_flight_of_every_node_are_summed() {
    let texts = [
        text(&[
            "ostrel_calls_in_flight{op=\"acme.billing.v1.Invoices/Issue\"} 2",
            "ostrel_calls_in_flight{op=\"other/Op\"} 1",
        ]),
        text(&["ostrel_calls_in_flight{op=\"acme.billing.v1.Invoices/Issue\"} 4"]),
    ];
    assert_eq!(in_flight_of(&texts), Ok(Some(7)));
}

#[test]
fn an_absent_gauge_beside_another_sampled_gauge_is_zero() {
    let texts = [
        text(&["ostrel_up 1"]),
        text(&["ostrel_registrations{op=\"x/Y\",group=\"bench\"} 1"]),
    ];
    assert_eq!(in_flight_of(&texts), Ok(Some(0)));
}

#[test]
fn no_sampled_gauge_on_any_node_is_unknown_and_not_zero() {
    assert_eq!(
        in_flight_of(&[text(&["ostrel_up 1"]), String::new()]),
        Ok(None)
    );
    assert_eq!(in_flight_of(&[]), Ok(None));
}

#[test]
fn a_value_that_is_no_count_is_an_error_naming_the_series() {
    for (value, shown) in [("-1", "-1"), ("NaN", "NaN"), ("1.5", "1.5")] {
        let series = format!("ostrel_calls_in_flight{{op=\"a/B\"}} {value}");
        let failed = in_flight_of(&[text(&[&series])]);
        assert_eq!(
            failed,
            Err(QuietError::NotACount {
                series: "ostrel_calls_in_flight".to_owned(),
                value: shown.to_owned()
            }),
            "{value}"
        );
    }
    assert_eq!(
        QuietError::NotACount {
            series: "ostrel_calls_in_flight".to_owned(),
            value: "-1".to_owned()
        }
        .to_string(),
        "the series `ostrel_calls_in_flight` reads -1, which is not a count of calls"
    );
}

#[tokio::test]
async fn a_gauge_that_falls_to_zero_ends_the_wait_at_the_read_that_says_so() {
    let mut reads = vec![Some(3_u64), Some(2), Some(0), Some(9)];
    reads.reverse();
    let mut taken = 0_usize;
    let waited = until_quiet(10, NO_PACE, async || {
        taken += 1;
        reads.pop().ok_or_else(|| "read too often".to_owned())
    })
    .await;
    assert_eq!(waited, Ok(()));
    assert_eq!(taken, 3);
}

#[tokio::test]
async fn a_gauge_nobody_exposes_yet_is_waited_for_and_then_read() {
    let mut reads = vec![None, None, Some(0_u64)];
    reads.reverse();
    let mut taken = 0_usize;
    let waited = until_quiet(10, NO_PACE, async || {
        taken += 1;
        reads.pop().ok_or_else(|| "read too often".to_owned())
    })
    .await;
    assert_eq!(waited, Ok(()));
    assert_eq!(taken, 3);
}

#[tokio::test]
async fn a_gauge_nobody_ever_exposes_fails_after_exactly_the_reads_allowed() {
    let mut taken = 0_usize;
    let waited = until_quiet(4, NO_PACE, async || {
        taken += 1;
        Ok(None)
    })
    .await;
    assert_eq!(waited, Err(QuietError::NoSampler { polls: 4 }));
    assert_eq!(taken, 4);
    assert_eq!(
        QuietError::NoSampler { polls: 4 }.to_string(),
        "no node exposed the sampled gauges in 4 reads of the nodes: the calls in flight cannot be told"
    );
}

#[tokio::test]
async fn a_gauge_that_never_falls_fails_after_exactly_the_reads_allowed_with_the_last_it_saw() {
    let mut taken = 0_usize;
    let waited = until_quiet(4, NO_PACE, async || {
        taken += 1;
        u64::try_from(10 - taken)
            .map(Some)
            .map_err(|error| error.to_string())
    })
    .await;
    assert_eq!(waited, Err(QuietError::NeverQuiet { polls: 4, last: 6 }));
    assert_eq!(taken, 4);
    assert_eq!(
        QuietError::NeverQuiet { polls: 4, last: 6 }.to_string(),
        "6 calls were still in flight after 4 reads of the nodes"
    );
}

#[tokio::test]
async fn a_read_that_fails_ends_the_wait_with_its_reason_at_once() {
    let mut taken = 0_usize;
    let waited = until_quiet(4, NO_PACE, async || {
        taken += 1;
        Err("node b did not answer /metrics".to_owned())
    })
    .await;
    assert_eq!(
        waited,
        Err(QuietError::Unreadable(
            "node b did not answer /metrics".to_owned()
        ))
    );
    assert_eq!(taken, 1);
}

#[test]
fn only_a_registration_the_run_made_shows_the_sampler_is_reporting_for_it() {
    let queue_depth = text(&["ostrel_queue_depth{op=\"x/Y\"} 0"]);
    assert_eq!(in_flight_of(&[queue_depth]), Ok(None));
    let no_registration = text(&["ostrel_registrations{op=\"x/Y\",group=\"bench\"} 0"]);
    assert_eq!(in_flight_of(&[no_registration]), Ok(None));
    let registered = text(&["ostrel_registrations{op=\"x/Y\",group=\"bench\"} 3"]);
    assert_eq!(in_flight_of(&[registered]), Ok(Some(0)));
}
