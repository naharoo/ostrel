use super::*;

const ENDPOINT: &str = "http://127.0.0.1:4455";
const CLIENT: &str = "matrix-client";
const SECRET: &str = "matrix-secret";

/// A shell that runs what the test scripts, standing in for a fixture of a language.
const SHELL: &str = "/bin/sh";

fn script(line: &str) -> Vec<String> {
    vec!["-c".to_owned(), line.to_owned()]
}

#[test]
fn a_responder_fixture_is_given_the_endpoint_the_credentials_and_its_group() {
    assert_eq!(
        responder_arguments(ENDPOINT, CLIENT, SECRET, "matrix-a"),
        [
            "--endpoint",
            ENDPOINT,
            "--client-id",
            CLIENT,
            "--secret",
            SECRET,
            "--group",
            "matrix-a"
        ]
    );
}

#[test]
fn a_caller_fixture_is_given_the_endpoint_the_credentials_and_its_exchange() {
    assert_eq!(
        caller_arguments(ENDPOINT, CLIENT, SECRET, Exchange::Channel),
        [
            "--endpoint",
            ENDPOINT,
            "--client-id",
            CLIENT,
            "--secret",
            SECRET,
            "--exchange",
            "channel"
        ]
    );
    assert_eq!(
        caller_arguments(ENDPOINT, CLIENT, SECRET, Exchange::Broadcast)[7],
        "broadcast"
    );
}

#[tokio::test]
async fn what_a_caller_printed_is_read_after_it_exited() {
    let read = transcript_of(
        Path::new(SHELL),
        &script("printf 'branch matrix-a 8\\nbranch matrix-b 8\\nend\\n'"),
    )
    .await
    .expect("the fixture ran");

    assert_eq!(
        read.lines(),
        vec!["branch matrix-a 8", "branch matrix-b 8", "end"]
    );
}

#[tokio::test]
async fn a_caller_that_printed_nothing_is_read_as_an_empty_transcript() {
    let read = transcript_of(Path::new(SHELL), &script("exit 0"))
        .await
        .expect("the fixture ran");

    assert!(read.lines().is_empty(), "{:?}", read.lines());
}

#[tokio::test]
async fn what_a_caller_printed_on_its_error_stream_is_no_part_of_its_transcript() {
    let read = transcript_of(
        Path::new(SHELL),
        &script("printf 'connecting\\n' >&2; printf 'digest 3\\n'"),
    )
    .await
    .expect("the fixture ran");

    assert_eq!(read.lines(), vec!["digest 3"]);
}

#[tokio::test]
async fn a_caller_that_failed_is_reported_with_what_it_said_on_both_streams() {
    let read = transcript_of(
        Path::new(SHELL),
        &script("printf 'response one\\n'; printf 'no responders\\n' >&2; exit 3"),
    )
    .await;

    let Err(FixtureFailed::Failed { said, .. }) = read else {
        panic!("a caller that exits non-zero fails, got {read:?}");
    };
    assert!(said.contains("response one"), "{said}");
    assert!(said.contains("no responders"), "{said}");
}

/// What a cell of the window reads: a caller that was refused printed its refusal and exited non-zero, and
/// both halves of that are facts of the attempt rather than a broken run.
#[tokio::test]
async fn a_caller_that_was_refused_is_an_attempt_that_printed_and_was_not_answered() {
    let (attempt, complained) = attempt_of(
        Path::new(SHELL),
        &script("printf 'failed: no\\n'; printf 'the sdk\\n' >&2; exit 1"),
    )
    .await
    .expect("the fixture ran");

    assert_eq!(attempt.transcript.lines(), vec!["failed: no"]);
    assert!(!attempt.answered);
    assert_eq!(complained, vec!["the sdk"]);
}

#[tokio::test]
async fn a_caller_that_was_answered_is_an_attempt_that_ended_well() {
    let (attempt, complained) = attempt_of(Path::new(SHELL), &script("printf 'digest 3\\n'"))
        .await
        .expect("the fixture ran");

    assert_eq!(attempt.transcript.lines(), vec!["digest 3"]);
    assert!(attempt.answered);
    assert!(complained.is_empty(), "{complained:?}");
}

#[tokio::test]
async fn a_fixture_that_is_no_program_is_reported_with_its_path() {
    let read = transcript_of(Path::new("/nowhere/at/all/caller"), &[]).await;

    let Err(FixtureFailed::NotStarted { fixture, .. }) = read else {
        panic!("a fixture that cannot be started fails, got {read:?}");
    };
    assert_eq!(fixture, Path::new("/nowhere/at/all/caller"));
}
