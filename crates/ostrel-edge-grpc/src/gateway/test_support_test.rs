use super::*;

fn reached() {
    tracing::info!("a callsite first reached on a thread without a logger");
}

#[test]
fn a_callsite_first_reached_on_a_thread_without_a_logger_is_still_captured_by_the_thread_that_has_one()
 {
    let (logs, _logger) = capturing_logs();

    std::thread::spawn(reached)
        .join()
        .expect("the other thread ends");
    reached();

    assert!(
        logs.line_with("a callsite first reached on a thread without a logger")
            .is_some(),
        "{}",
        logs.text()
    );
}

#[tokio::test(start_paused = true)]
#[should_panic(expected = "the node never idles did not end within 50ms of real time")]
async fn a_wait_that_never_lets_the_paused_clock_move_fails_on_real_time_saying_what_it_waited_for()
{
    let spinning = async {
        loop {
            tokio::task::yield_now().await;
        }
    };

    within(Duration::from_millis(50), "the node never idles", spinning).await;
}

#[tokio::test(start_paused = true)]
async fn a_wait_that_ends_is_answered_with_what_it_ended_with() {
    let ended = within(Duration::from_secs(60), "an answer", async { 7_u8 }).await;

    assert_eq!(ended, 7);
}
