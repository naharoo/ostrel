use super::*;

use crate::test_support::within_real_time;

/// A future that never completes and never leaves the runtime idle: it spins, as a loop with a bug does.
async fn spinning() {
    loop {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_runtime_that_never_goes_idle_fails_settled_at_the_real_time_bound_saying_what_it_waited_for()
 {
    let _spinner = tokio::spawn(spinning());
    let settling = tokio::spawn(settled_within(Duration::from_millis(50)));

    let ended = within_real_time("settled to fail at its own bound", settling)
        .await
        .expect_err("a runtime that never goes idle fails settled");

    let message = *ended
        .into_panic()
        .downcast::<String>()
        .expect("the failure says what it waited for");
    assert_eq!(
        message,
        "the runtime to go idle did not end within 50ms of real time"
    );
}

#[tokio::test(start_paused = true)]
async fn a_runtime_that_goes_idle_settles() {
    settled_within(Duration::from_secs(60)).await;
}
