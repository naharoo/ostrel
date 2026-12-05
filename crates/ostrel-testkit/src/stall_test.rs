use std::time::Duration;

use super::*;

#[tokio::test(start_paused = true)]
async fn a_future_that_finishes_in_time_answers_its_value() {
    let answered = within("a quick thing", Duration::from_secs(5), async { 42 }).await;

    assert_eq!(answered, Ok(42));
}

#[tokio::test(start_paused = true)]
async fn a_future_that_never_finishes_fails_naming_what_stalled_and_for_how_long() {
    let stalled = within(
        "the handler starting",
        Duration::from_secs(5),
        std::future::pending::<()>(),
    )
    .await;

    assert_eq!(
        stalled,
        Err(Stalled {
            what: "the handler starting".to_owned(),
            after: Duration::from_secs(5),
        })
    );
    assert_eq!(
        stalled.map_err(|stall| stall.to_string()),
        Err("the handler starting did not finish within 5s".to_owned())
    );
}
