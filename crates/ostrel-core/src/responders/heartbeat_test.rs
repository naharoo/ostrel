use ostrel_gateway_proto::ostrel::gateway::v1::Progress;

use super::*;

const MAX_MESSAGE_CHARS: usize = 256;
fn id() -> ReportId {
    ReportId::from_nonzero(std::num::NonZeroU64::MIN)
}

fn text_of(chars: usize) -> String {
    "a".repeat(chars)
}

#[test]
fn a_report_with_neither_percent_nor_message_is_valid() {
    let report =
        ProgressReport::new(None, String::new(), id()).expect("an empty report is a report");

    assert_eq!(
        Progress::from(report),
        Progress {
            percent: None,
            message: String::new(),
            at: None
        }
    );
}

#[test]
fn a_percent_of_zero_and_of_one_hundred_are_valid() {
    for percent in [0, 100] {
        let report = ProgressReport::new(Some(percent), "working".to_owned(), id())
            .expect("the percent is within bounds");

        assert_eq!(
            Progress::from(report),
            Progress {
                percent: Some(percent),
                message: "working".to_owned(),
                at: None
            }
        );
    }
}

#[test]
fn a_percent_over_one_hundred_is_refused() {
    assert_eq!(
        ProgressReport::new(Some(101), String::new(), id()),
        Err(InvalidProgressReport::PercentOutOfRange { percent: 101 })
    );
}

#[test]
fn a_message_of_exactly_the_limit_is_valid() {
    let report = ProgressReport::new(None, text_of(MAX_MESSAGE_CHARS), id())
        .expect("the message is at the limit");

    assert_eq!(
        Progress::from(report).message.chars().count(),
        MAX_MESSAGE_CHARS
    );
}

#[test]
fn a_message_one_character_over_the_limit_is_refused() {
    assert_eq!(
        ProgressReport::new(None, text_of(MAX_MESSAGE_CHARS + 1), id()),
        Err(InvalidProgressReport::MessageTooLong {
            chars: MAX_MESSAGE_CHARS + 1
        })
    );
}

#[test]
fn the_limit_counts_characters_not_bytes() {
    let report = ProgressReport::new(None, "é".repeat(MAX_MESSAGE_CHARS), id())
        .expect("two hundred and fifty-six characters are within the limit");

    assert_eq!(
        Progress::from(report).message.chars().count(),
        MAX_MESSAGE_CHARS
    );
}

#[test]
fn the_errors_say_what_is_wrong() {
    assert_eq!(
        InvalidProgressReport::PercentOutOfRange { percent: 101 }.to_string(),
        "a progress percent is 0 to 100, not 101"
    );
    assert_eq!(
        InvalidProgressReport::MessageTooLong { chars: 300 }.to_string(),
        "a progress message is at most 256 characters, not 300"
    );
}
