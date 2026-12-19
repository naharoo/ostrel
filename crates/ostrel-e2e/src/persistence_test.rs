use std::cell::Cell;

use super::*;

/// Patience of a fixed number of failed attempts, counting each pause.
struct Attempts {
    allowed: usize,
    failed: Cell<usize>,
    paused: Cell<usize>,
}

impl Attempts {
    fn allowing(allowed: usize) -> Self {
        Self {
            allowed,
            failed: Cell::new(0),
            paused: Cell::new(0),
        }
    }
}

impl Patience for Attempts {
    fn spent(&self) -> bool {
        self.failed.set(self.failed.get() + 1);
        self.failed.get() >= self.allowed
    }

    async fn pause(&self) {
        self.paused.set(self.paused.get() + 1);
    }
}

/// An attempt that is refused `refusals` times, each with its own number, and then answers.
fn refused_then_answering(
    refusals: usize,
    made: &Cell<usize>,
) -> impl AsyncFnMut() -> Result<&'static str, String> {
    async move || {
        made.set(made.get() + 1);
        if made.get() > refusals {
            Ok("answered")
        } else {
            Err(format!("refused {}", made.get()))
        }
    }
}

#[tokio::test]
async fn an_attempt_that_answers_is_made_once_and_never_paused_for() {
    let patience = Attempts::allowing(5);
    let made = Cell::new(0);

    let answer = until_answered(&patience, |_refusal| true, refused_then_answering(0, &made)).await;

    assert_eq!(answer, Ok("answered"));
    assert_eq!((made.get(), patience.paused.get()), (1, 0));
}

#[tokio::test]
async fn refusals_are_outlasted_one_pause_each_until_it_answers() {
    let patience = Attempts::allowing(5);
    let made = Cell::new(0);

    let answer = until_answered(&patience, |_refusal| true, refused_then_answering(3, &made)).await;

    assert_eq!(answer, Ok("answered"));
    assert_eq!((made.get(), patience.paused.get()), (4, 3));
}

#[tokio::test]
async fn spent_patience_returns_the_last_refusal_not_the_first() {
    let patience = Attempts::allowing(3);
    let made = Cell::new(0);

    let answer = until_answered(
        &patience,
        |_refusal| true,
        refused_then_answering(100, &made),
    )
    .await;

    assert_eq!(answer, Err("refused 3".to_owned()));
    assert_eq!((made.get(), patience.paused.get()), (3, 2));
}

#[tokio::test]
async fn an_answer_on_the_last_attempt_the_patience_allows_is_returned() {
    let patience = Attempts::allowing(3);
    let made = Cell::new(0);

    let answer = until_answered(&patience, |_refusal| true, refused_then_answering(2, &made)).await;

    assert_eq!(answer, Ok("answered"));
    assert_eq!(made.get(), 3);
}

#[tokio::test(start_paused = true)]
async fn the_clock_patience_is_spent_once_its_time_has_passed_and_not_before() {
    let patience = OnTheClock::starting_now(Duration::from_secs(10), Duration::from_secs(1));
    assert!(!patience.spent());

    tokio::time::advance(Duration::from_secs(10)).await;
    assert!(!patience.spent(), "exactly the time given is not past it");

    tokio::time::advance(Duration::from_millis(1)).await;
    assert!(patience.spent());
}

#[tokio::test(start_paused = true)]
async fn the_clock_patience_pauses_for_the_time_between_attempts() {
    let patience = OnTheClock::starting_now(Duration::from_secs(10), Duration::from_secs(1));
    let before = Instant::now();

    patience.pause().await;

    assert_eq!(Instant::now() - before, Duration::from_secs(1));
}

#[tokio::test]
async fn a_refusal_the_wait_does_not_outlast_is_returned_at_once_without_a_pause() {
    let patience = Attempts::allowing(5);
    let made = Cell::new(0);

    let answer = until_answered(
        &patience,
        |refusal: &String| refusal != "refused 2",
        refused_then_answering(100, &made),
    )
    .await;

    assert_eq!(answer, Err("refused 2".to_owned()));
    assert_eq!(
        (made.get(), patience.paused.get()),
        (2, 1),
        "the first refusal was outlasted, the second was returned where it came"
    );
}

#[test]
fn only_the_refusals_a_cluster_that_is_coming_up_gives_are_outlasted() {
    let outlasted: Vec<u16> = [200, 400, 401, 403, 404, 409, 422, 429, 500, 502, 503, 504]
        .into_iter()
        .filter(|status| warm_up_refusal(*status))
        .collect();

    assert_eq!(outlasted, [401, 502, 503, 504]);
}
