use std::time::Duration;

use ostrel_gateway_proto::identifiers::Ts;
use ostrel_gateway_proto::ostrel::gateway::v1::Progress;

use super::*;

const SECOND: i64 = 1_000_000;

fn ts(micros: i64) -> Ts {
    Ts::try_from(micros).expect("a valid instant")
}

fn report(percent: Option<u32>, message: &str) -> Progress {
    Progress {
        percent,
        message: message.to_owned(),
        at: None,
    }
}

fn read(report: Progress, micros: i64) -> Reported {
    Reported {
        report,
        read_at: ts(micros),
    }
}

fn feed_that_sent(report: Progress, micros: i64) -> ProgressFeed {
    let mut feed = ProgressFeed::new();
    feed.sent(&read(report, micros));
    feed
}

#[test]
fn a_window_is_one_second() {
    assert_eq!(PROGRESS_WINDOW, Duration::from_secs(1));
}

#[test]
fn a_wake_that_found_no_report_offers_nothing() {
    assert_eq!(ProgressFeed::new().offer(None), Offer::Nothing);
    assert_eq!(
        feed_that_sent(report(Some(10), "a"), 5 * SECOND).offer(None),
        Offer::Nothing
    );
}

#[test]
fn the_first_report_is_offered_at_once() {
    let found = read(report(Some(10), "a"), 5 * SECOND);

    assert_eq!(
        ProgressFeed::new().offer(Some(&found)),
        Offer::Send(report(Some(10), "a"))
    );
}

#[test]
fn a_report_that_was_sent_is_not_offered_again_in_or_after_its_window() {
    let mut feed = feed_that_sent(report(Some(10), "a"), 5 * SECOND);

    for micros in [5 * SECOND, 5 * SECOND + 1, 6 * SECOND, 3_600 * SECOND] {
        assert_eq!(
            feed.offer(Some(&read(report(Some(10), "a"), micros))),
            Offer::Nothing,
            "read at {micros}"
        );
    }
}

#[test]
fn a_report_that_changed_inside_the_window_is_held_for_exactly_the_rest_of_it() {
    let mut feed = feed_that_sent(report(Some(10), "a"), 5 * SECOND);

    assert_eq!(
        feed.offer(Some(&read(report(Some(11), "a"), 5 * SECOND))),
        Offer::Hold {
            opens_in: Duration::from_secs(1)
        }
    );
    assert_eq!(
        feed.offer(Some(&read(report(Some(11), "a"), 5 * SECOND + 400_000))),
        Offer::Hold {
            opens_in: Duration::from_millis(600)
        }
    );
    assert_eq!(
        feed.offer(Some(&read(report(Some(11), "a"), 6 * SECOND - 1))),
        Offer::Hold {
            opens_in: Duration::from_micros(1)
        },
        "one microsecond before the window opens"
    );
}

#[test]
fn a_report_that_changed_is_offered_from_the_instant_the_window_opens() {
    let mut feed = feed_that_sent(report(Some(10), "a"), 5 * SECOND);

    for micros in [6 * SECOND, 6 * SECOND + 1, 3_600 * SECOND] {
        assert_eq!(
            feed.offer(Some(&read(report(Some(11), "a"), micros))),
            Offer::Send(report(Some(11), "a")),
            "read at {micros}"
        );
    }
}

#[test]
fn a_report_differs_by_its_percent_its_message_or_its_time_alone() {
    let sent = Progress {
        percent: Some(10),
        message: "a".to_owned(),
        at: Some(prost_types::Timestamp {
            seconds: 1,
            nanos: 0,
        }),
    };
    let mut feed = feed_that_sent(sent.clone(), 5 * SECOND);
    let later = 7 * SECOND;
    let variants = [
        Progress {
            percent: Some(11),
            ..sent.clone()
        },
        Progress {
            message: "b".to_owned(),
            ..sent.clone()
        },
        Progress {
            at: Some(prost_types::Timestamp {
                seconds: 2,
                nanos: 0,
            }),
            ..sent.clone()
        },
        Progress {
            at: None,
            ..sent.clone()
        },
    ];

    for variant in variants {
        assert_eq!(
            feed.offer(Some(&read(variant.clone(), later))),
            Offer::Send(variant.clone()),
            "{variant:?}"
        );
    }
    assert_eq!(
        feed.offer(Some(&read(sent, later))),
        Offer::Nothing,
        "the same percent, message and time is the same report"
    );
}

#[test]
fn no_percent_zero_and_one_hundred_are_three_reports_and_an_empty_message_is_sent() {
    let none = report(None, "");
    let zero = report(Some(0), "");
    let full = report(Some(100), "");

    assert_eq!(
        ProgressFeed::new().offer(Some(&read(none.clone(), SECOND))),
        Offer::Send(none.clone())
    );
    let mut feed = feed_that_sent(none, SECOND);
    assert_eq!(
        feed.offer(Some(&read(zero.clone(), 3 * SECOND))),
        Offer::Send(zero.clone())
    );
    let mut feed = feed_that_sent(zero, 3 * SECOND);
    assert_eq!(
        feed.offer(Some(&read(full.clone(), 5 * SECOND))),
        Offer::Send(full)
    );
}

#[test]
fn a_percent_that_goes_back_is_sent_as_the_record_holds_it() {
    let mut feed = feed_that_sent(report(Some(80), "attempt 1"), SECOND);

    assert_eq!(
        feed.offer(Some(&read(report(Some(5), "attempt 2"), 3 * SECOND))),
        Offer::Send(report(Some(5), "attempt 2"))
    );
}

#[test]
fn a_held_report_that_went_back_to_the_one_sent_is_nothing_new() {
    let mut feed = feed_that_sent(report(Some(10), "a"), 5 * SECOND);

    assert_eq!(
        feed.offer(Some(&read(report(Some(10), "a"), 6 * SECOND))),
        Offer::Nothing
    );
}

#[test]
fn a_report_that_was_offered_but_not_marked_sent_is_offered_again() {
    let mut feed = ProgressFeed::new();
    let found = read(report(Some(10), "a"), 5 * SECOND);

    assert_eq!(feed.offer(Some(&found)), Offer::Send(report(Some(10), "a")));
    assert_eq!(
        feed.offer(Some(&found)),
        Offer::Send(report(Some(10), "a")),
        "a frame that could not be sent leaves the stream owing it"
    );
    feed.sent(&found);
    assert_eq!(feed.offer(Some(&found)), Offer::Nothing);
}

#[test]
fn marking_a_report_sent_starts_the_window_from_that_read() {
    let mut feed = feed_that_sent(report(Some(10), "a"), 5 * SECOND);
    feed.sent(&read(report(Some(20), "a"), 9 * SECOND));

    assert_eq!(
        feed.offer(Some(&read(report(Some(30), "a"), 9 * SECOND + 250_000))),
        Offer::Hold {
            opens_in: Duration::from_millis(750)
        }
    );
}

#[test]
fn a_read_before_the_last_send_holds_for_one_window_at_most() {
    let mut feed = feed_that_sent(report(Some(10), "a"), 100 * SECOND);

    assert_eq!(
        feed.offer(Some(&read(report(Some(11), "a"), 50 * SECOND))),
        Offer::Hold {
            opens_in: PROGRESS_WINDOW
        },
        "a clock that moved back never holds a report longer than a window"
    );
}

#[test]
fn reads_dated_before_the_last_send_hold_one_window_from_the_first_of_them_and_then_send() {
    let mut feed = feed_that_sent(report(Some(10), "a"), 100 * SECOND);

    assert_eq!(
        feed.offer(Some(&read(report(Some(11), "a"), 50 * SECOND))),
        Offer::Hold {
            opens_in: PROGRESS_WINDOW
        }
    );
    assert_eq!(
        feed.offer(Some(&read(report(Some(12), "a"), 50 * SECOND + 500_000))),
        Offer::Hold {
            opens_in: Duration::from_millis(500)
        },
        "the window runs from the read that found time gone back"
    );
    assert_eq!(
        feed.offer(Some(&read(report(Some(13), "a"), 51 * SECOND))),
        Offer::Send(report(Some(13), "a")),
        "a window after it the report is sent, not held until time catches up with the last send"
    );
}

#[test]
fn time_that_goes_back_twice_starts_the_window_again_from_the_earlier_read() {
    let mut feed = feed_that_sent(report(Some(10), "a"), 100 * SECOND);

    assert_eq!(
        feed.offer(Some(&read(report(Some(11), "a"), 50 * SECOND))),
        Offer::Hold {
            opens_in: PROGRESS_WINDOW
        }
    );
    assert_eq!(
        feed.offer(Some(&read(report(Some(12), "a"), 40 * SECOND))),
        Offer::Hold {
            opens_in: PROGRESS_WINDOW
        },
        "a read earlier still is the start of the window"
    );
    assert_eq!(
        feed.offer(Some(&read(report(Some(13), "a"), 40 * SECOND + 999_999))),
        Offer::Hold {
            opens_in: Duration::from_micros(1)
        }
    );
    assert_eq!(
        feed.offer(Some(&read(report(Some(14), "a"), 41 * SECOND))),
        Offer::Send(report(Some(14), "a"))
    );
}

#[test]
fn a_read_of_the_report_last_sent_at_an_earlier_time_neither_sends_nor_moves_the_window() {
    let mut feed = feed_that_sent(report(Some(10), "a"), 100 * SECOND);

    assert_eq!(
        feed.offer(Some(&read(report(Some(10), "a"), 50 * SECOND))),
        Offer::Nothing
    );
    assert_eq!(
        feed.offer(Some(&read(report(Some(11), "a"), 100 * SECOND + 250_000))),
        Offer::Hold {
            opens_in: Duration::from_millis(750)
        }
    );
}
