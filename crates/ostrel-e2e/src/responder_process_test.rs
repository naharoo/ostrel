use super::*;

/// A process that says what it is told to (`say <line>`) and hands back every fence, as the responder does.
fn echoing() -> ResponderProcess {
    let mut command = Command::new("sh");
    command.arg("-c").arg(
        r#"while IFS= read -r line; do
            case "$line" in
                "say "*) echo "${line#say }" ;;
                "fence "*) echo "$line" ;;
            esac
        done"#,
    );
    ResponderProcess::spawn(command).expect("sh starts")
}

async fn said(responder: &ResponderProcess, line: &str) {
    let mut stdin = responder.stdin.lock().await;
    let stdin = stdin.as_mut().expect("the responder reads input");
    write_line(stdin, &format!("say {line}"))
        .await
        .expect("the responder takes a line");
}

#[tokio::test]
async fn a_count_is_read_after_every_line_said_before_the_fence_is_in_the_log() {
    let responder = echoing();
    for _ in 0..50 {
        said(&responder, "started a").await;
    }

    let counted = responder.settled_count("started a").await;

    assert_eq!(counted.expect("the responder hands back its fence"), 50);
}

#[tokio::test]
async fn exactly_the_count_wanted_passes_and_one_line_more_fails_saying_what_was_seen() {
    let responder = echoing();
    said(&responder, "started a").await;
    said(&responder, "started a").await;
    said(&responder, "started b").await;

    let exact = responder.exactly("started a", 2).await;
    let one_short = responder.exactly("started a", 1).await;
    let none = responder.exactly("started c", 0).await;

    assert!(exact.is_ok(), "{exact:?}");
    assert!(none.is_ok(), "{none:?}");
    let Err(CountError::Counted {
        event,
        wanted,
        found,
        seen,
    }) = one_short
    else {
        panic!("a count of two wanted as one passed: {one_short:?}");
    };
    assert_eq!((event.as_str(), wanted, found), ("started a", 1, 2),);
    assert!(seen.contains(&"started b".to_owned()), "{seen:?}");
}

#[tokio::test]
async fn waiting_for_a_count_the_responder_never_reaches_fails_saying_what_it_said() {
    let responder = echoing();
    said(&responder, "started a").await;
    responder
        .event("the one line", "started a", GRACE)
        .await
        .expect("the responder says the line it was told to");

    let reached = responder
        .until_count("started a", 2, Duration::from_millis(300))
        .await;

    let Err(CountError::NotReached { wanted, seen, .. }) = reached else {
        panic!("a count of two was reached with one line: {reached:?}");
    };
    assert_eq!(wanted, 2);
    assert_eq!(seen, vec!["started a".to_owned()]);
}

#[tokio::test]
async fn a_responder_that_has_exited_has_all_it_said_counted() {
    let mut command = Command::new("sh");
    command.arg("-c").arg("echo started a; echo started a");
    let mut responder = ResponderProcess::spawn(command).expect("sh starts");
    responder
        .exited_within(GRACE)
        .await
        .expect("the process ends on its own");

    let counted = responder.settled_count("started a").await;

    assert_eq!(counted.expect("an ended responder is read to its end"), 2);
}

#[tokio::test]
async fn advancing_the_responders_clock_writes_the_milliseconds_as_one_line_it_reads() {
    let mut command = Command::new("sh");
    command.arg("-c").arg(
        r#"while IFS= read -r line; do
            case "$line" in
                "advance "*) echo "advanced ${line#advance }" ;;
            esac
        done"#,
    );
    let mut responder = ResponderProcess::spawn(command).expect("sh starts");

    responder
        .advance_clock(Duration::from_millis(22_500))
        .await
        .expect("the responder takes a line");

    responder
        .event("the clock moving", "advanced 22500", GRACE)
        .await
        .expect("the responder was told to advance by 22500 ms");
}

#[tokio::test]
async fn a_responder_that_reads_no_more_input_cannot_have_its_clock_advanced() {
    let mut command = Command::new("sh");
    command.arg("-c").arg("exit 0");
    let mut responder = ResponderProcess::spawn(command).expect("sh starts");
    responder.stdin.lock().await.take();

    let advanced = responder.advance_clock(Duration::from_secs(1)).await;

    assert_eq!(
        advanced.expect_err("there is nobody to tell").to_string(),
        "the responder reads no more input"
    );
}

fn saying(script: &str) -> ResponderProcess {
    let mut command = Command::new("sh");
    command.arg("-c").arg(script);
    ResponderProcess::spawn(command).expect("sh starts")
}

#[tokio::test]
async fn a_responder_that_says_it_is_ready_is_ready() {
    let responder = saying("echo started a; echo ready; cat");

    let ready = responder.until_ready(GRACE).await;

    assert!(ready.is_ok(), "{ready:?}");
}

#[tokio::test]
async fn a_responder_that_says_why_it_is_not_ready_fails_with_that_reason_and_what_it_said() {
    let responder = saying("echo started a; echo 'not ready: the node refused it'; cat");

    let ready = responder.until_ready(GRACE).await;

    let Err(ReadyError::Refused { reason, seen }) = ready else {
        panic!("a refused responder was ready: {ready:?}");
    };
    assert_eq!(reason, "the node refused it");
    assert_eq!(
        seen,
        vec![
            "started a".to_owned(),
            "not ready: the node refused it".to_owned()
        ]
    );
}

#[tokio::test]
async fn a_responder_that_ended_without_saying_it_is_ready_fails_with_everything_it_said() {
    let responder = saying("echo it broke >&2");

    let ready = responder.until_ready(GRACE).await;

    let Err(ReadyError::Ended { seen }) = ready else {
        panic!("a responder that ended was ready: {ready:?}");
    };
    assert_eq!(seen, vec!["it broke".to_owned()]);
}

#[tokio::test]
async fn a_responder_that_says_nothing_more_fails_at_the_bound_saying_what_it_said() {
    let responder = saying("echo started a; cat");
    responder
        .event("the first line read", "started a", GRACE)
        .await
        .expect("the responder said its first line");
    // The responder has said everything it will say; from here the bound is the subject and runs on paused time.
    tokio::time::pause();
    let bound = GRACE;

    let ready = responder.until_ready(bound).await;

    let Err(ReadyError::NotReached { within, seen }) = ready else {
        panic!("a silent responder was ready: {ready:?}");
    };
    assert_eq!(within, bound);
    assert_eq!(seen, vec!["started a".to_owned()]);
}

#[tokio::test]
async fn a_line_that_only_starts_like_the_ready_line_is_not_the_ready_line() {
    let responder = saying("echo 'ready o-1'");

    let ready = responder.until_ready(GRACE).await;

    let Err(ReadyError::Ended { seen }) = ready else {
        panic!("a line that starts like the ready line was taken for it: {ready:?}");
    };
    assert_eq!(seen, vec!["ready o-1".to_owned()]);
}

#[tokio::test]
async fn a_responder_that_is_running_is_said_to_be_running() {
    let responder = echoing();

    assert!(responder.liveness().is_running());
}

#[tokio::test]
async fn a_responder_that_was_killed_is_not_running() {
    let mut responder = echoing();
    let liveness = responder.liveness();

    responder.kill().await.expect("the responder is killed");

    assert!(!liveness.is_running());
}

#[tokio::test]
async fn a_responder_that_ended_on_its_own_is_not_running() {
    let mut command = Command::new("sh");
    command.arg("-c").arg("echo started a");
    let mut responder = ResponderProcess::spawn(command).expect("sh starts");
    let liveness = responder.liveness();
    responder
        .exited_within(GRACE)
        .await
        .expect("the process ends on its own");

    assert!(!liveness.is_running());
}

#[tokio::test]
async fn a_responder_whose_handle_was_dropped_is_not_running_and_the_liveness_kept_it_alive_for_no_one()
 {
    let responder = echoing();
    let liveness = responder.liveness();

    drop(responder);

    assert!(!liveness.is_running());
}

#[tokio::test]
async fn a_responder_whose_process_is_being_waited_for_is_running() {
    let responder = echoing();
    let liveness = responder.liveness();
    let _waiting = responder.child.lock().await;

    assert!(liveness.is_running());
}

#[tokio::test]
async fn the_lines_with_a_prefix_are_read_in_order_after_the_fence_and_no_other_line_comes_with_them()
 {
    let responder = echoing();
    said(&responder, "handled a 10").await;
    said(&responder, "started b").await;
    said(&responder, "handled c 30").await;
    said(&responder, "handledx d 40").await;

    let lines = responder.settled_lines("handled ").await;

    assert_eq!(
        lines.expect("the responder hands back its fence"),
        ["handled a 10", "handled c 30"]
    );
}

#[tokio::test]
async fn a_responder_that_said_none_of_a_prefix_has_no_lines_of_it() {
    let responder = echoing();
    said(&responder, "started b").await;

    assert_eq!(
        responder.settled_lines("handled ").await.expect("fenced"),
        Vec::<String>::new()
    );
}
