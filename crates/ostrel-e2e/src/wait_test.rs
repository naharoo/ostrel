use std::cell::Cell;

use super::*;

#[tokio::test(start_paused = true)]
async fn until_answers_the_first_found_value_after_asking_again() {
    let asked = Cell::new(0_u32);

    let found = until("the third look", Duration::from_secs(5), || {
        asked.set(asked.get() + 1);
        std::future::ready((asked.get() == 3).then_some("found"))
    })
    .await;

    assert_eq!(found, Ok("found"));
    assert_eq!(asked.get(), 3);
}

#[tokio::test(start_paused = true)]
async fn until_stalls_naming_what_it_waited_for_when_the_condition_never_holds() {
    let found = until::<(), _, _>(
        "a condition that never holds",
        Duration::from_secs(1),
        || std::future::ready(None),
    )
    .await;

    assert_eq!(
        found,
        Err(Stalled {
            what: "a condition that never holds",
            within: Duration::from_secs(1),
        })
    );
}

#[tokio::test(start_paused = true)]
async fn bounded_answers_a_future_that_finishes_in_time() {
    let answered = bounded("a quick answer", Duration::from_secs(1), async { 7 }).await;

    assert_eq!(answered, Ok(7));
}

#[tokio::test(start_paused = true)]
async fn bounded_stalls_on_a_future_that_never_finishes() {
    let answered = bounded(
        "a future that never finishes",
        Duration::from_secs(2),
        std::future::pending::<()>(),
    )
    .await;

    assert_eq!(
        answered,
        Err(Stalled {
            what: "a future that never finishes",
            within: Duration::from_secs(2),
        })
    );
}

#[test]
fn a_stall_says_what_did_not_happen_and_for_how_long() {
    let stalled = Stalled {
        what: "the node getting ready",
        within: Duration::from_secs(3),
    };

    assert_eq!(
        stalled.to_string(),
        "the node getting ready did not happen within 3s"
    );
}
