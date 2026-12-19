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
    .await;

    assert_eq!(
        read.map(|transcript| transcript.lines().to_vec()),
        Ok(vec![
            "branch matrix-a 8".to_owned(),
            "branch matrix-b 8".to_owned(),
            "end".to_owned()
        ])
    );
}

#[tokio::test]
async fn a_caller_that_printed_nothing_is_read_as_an_empty_transcript() {
    let read = transcript_of(Path::new(SHELL), &script("exit 0")).await;

    assert_eq!(
        read.map(|transcript| transcript.lines().to_vec()),
        Ok(vec![])
    );
}

#[tokio::test]
async fn what_a_caller_printed_on_its_error_stream_is_no_part_of_its_transcript() {
    let read = transcript_of(
        Path::new(SHELL),
        &script("printf 'connecting\\n' >&2; printf 'digest 3\\n'"),
    )
    .await;

    assert_eq!(
        read.map(|transcript| transcript.lines().to_vec()),
        Ok(vec!["digest 3".to_owned()])
    );
}

#[tokio::test]
async fn a_caller_that_failed_is_reported_with_what_it_said_on_both_streams() {
    let read = transcript_of(
        Path::new(SHELL),
        &script("printf 'response one\\n'; printf 'no responders\\n' >&2; exit 3"),
    )
    .await;

    let Err(FixtureFailed::Ended { status, said }) = read else {
        panic!("a caller that exits non-zero fails, got {read:?}");
    };
    assert_eq!(status.code(), Some(3));
    assert!(said.contains("response one"), "{said}");
    assert!(said.contains("no responders"), "{said}");
}

#[tokio::test]
async fn a_fixture_that_is_no_program_is_reported_with_its_path() {
    let read = transcript_of(Path::new("/nowhere/at/all/caller"), &[]).await;

    let Err(FixtureFailed::NotStarted { fixture, .. }) = read else {
        panic!("a fixture that cannot be started fails, got {read:?}");
    };
    assert_eq!(fixture, Path::new("/nowhere/at/all/caller"));
}
