use super::*;

const GROUPS: [&str; 2] = ["matrix-a", "matrix-b"];

fn groups() -> Vec<String> {
    GROUPS.iter().map(|group| (*group).to_owned()).collect()
}

fn transcript(lines: &[&str]) -> Transcript {
    Transcript::of(lines.iter().map(|line| (*line).to_owned()).collect())
}

fn checked(exchange: Exchange, lines: &[&str]) -> Result<(), Mismatch> {
    check(exchange, Language::Rust, &groups(), &transcript(lines))
}

#[test]
fn the_script_of_every_exchange_names_the_runtime_that_answered() {
    assert_eq!(
        scripted(Exchange::RequestResponse, Language::Java, &groups()),
        ["response matrix-1@ostrel-java"]
    );
    assert_eq!(
        scripted(Exchange::RequestStream, Language::Python, &groups()),
        [
            "item ostrel-python 0",
            "item ostrel-python 1",
            "item ostrel-python 2",
            "end"
        ]
    );
    assert_eq!(
        scripted(Exchange::StreamRequest, Language::TypeScript, &groups()),
        ["digest 3"]
    );
    assert_eq!(
        scripted(Exchange::Channel, Language::Rust, &groups()),
        ["item ostrel-rust A", "item ostrel-rust B", "end"]
    );
}

#[test]
fn the_branches_of_a_broadcast_are_one_per_group_in_the_order_of_their_names() {
    let unsorted = vec!["matrix-b".to_owned(), "matrix-a".to_owned()];

    assert_eq!(
        scripted(Exchange::Broadcast, Language::Rust, &unsorted),
        ["branch matrix-a 8", "branch matrix-b 8", "end"]
    );
}

#[test]
fn the_scripted_transcript_of_every_exchange_is_accepted() {
    for exchange in Exchange::ALL {
        let script = scripted(exchange, Language::Rust, &groups());
        assert_eq!(
            check(
                exchange,
                Language::Rust,
                &groups(),
                &Transcript::of(script.clone())
            ),
            Ok(()),
            "{exchange}"
        );
        assert!(!script.is_empty(), "{exchange} scripts nothing");
    }
}

#[test]
fn a_transcript_naming_another_runtime_is_refused() {
    assert_eq!(
        checked(
            Exchange::RequestResponse,
            &["response matrix-1@ostrel-java"]
        ),
        Err(Mismatch {
            exchange: Exchange::RequestResponse,
            expected: vec!["response matrix-1@ostrel-rust".to_owned()],
            seen: vec!["response matrix-1@ostrel-java".to_owned()],
        })
    );
}

#[test]
fn a_stream_that_stopped_short_is_refused() {
    assert!(
        checked(
            Exchange::RequestStream,
            &["item ostrel-rust 0", "item ostrel-rust 1", "end"]
        )
        .is_err()
    );
}

#[test]
fn a_stream_with_one_item_too_many_is_refused() {
    assert!(
        checked(
            Exchange::RequestStream,
            &[
                "item ostrel-rust 0",
                "item ostrel-rust 1",
                "item ostrel-rust 2",
                "item ostrel-rust 3",
                "end"
            ]
        )
        .is_err()
    );
}

#[test]
fn items_out_of_order_are_refused() {
    assert!(
        checked(
            Exchange::RequestStream,
            &[
                "item ostrel-rust 1",
                "item ostrel-rust 0",
                "item ostrel-rust 2",
                "end"
            ]
        )
        .is_err()
    );
}

#[test]
fn a_stream_that_never_ended_is_refused() {
    assert!(
        checked(
            Exchange::RequestStream,
            &[
                "item ostrel-rust 0",
                "item ostrel-rust 1",
                "item ostrel-rust 2"
            ]
        )
        .is_err()
    );
}

#[test]
fn a_digest_of_another_count_is_refused() {
    assert!(checked(Exchange::StreamRequest, &["digest 2"]).is_err());
}

#[test]
fn a_channel_that_did_not_answer_in_upper_case_is_refused() {
    assert!(
        checked(
            Exchange::Channel,
            &["item ostrel-rust a", "item ostrel-rust b", "end"]
        )
        .is_err()
    );
}

#[test]
fn a_broadcast_short_of_a_branch_is_refused() {
    assert!(checked(Exchange::Broadcast, &["branch matrix-a 8", "end"]).is_err());
}

#[test]
fn a_branch_of_another_group_is_refused() {
    assert!(
        checked(
            Exchange::Broadcast,
            &["branch matrix-a 8", "branch matrix-c 8", "end"]
        )
        .is_err()
    );
}

#[test]
fn a_branch_that_answered_another_value_is_refused() {
    assert!(
        checked(
            Exchange::Broadcast,
            &["branch matrix-a 8", "branch matrix-b 7", "end"]
        )
        .is_err()
    );
}

#[test]
fn a_caller_that_said_nothing_is_refused() {
    for exchange in Exchange::ALL {
        assert!(checked(exchange, &[]).is_err(), "{exchange}");
    }
}

#[test]
fn a_mismatch_says_the_exchange_what_was_expected_and_what_was_seen() {
    let refused = checked(Exchange::StreamRequest, &["digest 2"]).unwrap_err();

    assert_eq!(
        refused.to_string(),
        "the stream-request caller printed [\"digest 2\"], not [\"digest 3\"]"
    );
}
