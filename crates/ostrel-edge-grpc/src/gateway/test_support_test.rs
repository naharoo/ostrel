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

#[test]
fn a_watchdog_that_is_dropped_ends_its_thread_at_once_instead_of_sleeping_out_its_bound() {
    let (ended, told) = std::sync::mpsc::channel::<()>();
    let _dropper = std::thread::spawn(move || {
        let (watchdog, _reached) = Watchdog::start(Duration::from_secs(3600));
        drop(watchdog);
        let _told = ended.send(());
    });

    told.recv_timeout(Duration::from_secs(20))
        .expect("the watchdog thread ended when it was dropped");
}

#[tokio::test(start_paused = true)]
async fn the_claim_reading_of_a_fake_node_counts_from_its_own_first_reading() {
    let first = FakeNode::new();
    assert_eq!(first.runtime_reading(), Duration::ZERO);
    tokio::time::advance(Duration::from_secs(10)).await;

    let second = FakeNode::new();

    assert_eq!(
        (second.runtime_reading(), first.runtime_reading()),
        (Duration::ZERO, Duration::from_secs(10)),
        "a reading shared by every node of the process would give the second the first one's origin"
    );
}
