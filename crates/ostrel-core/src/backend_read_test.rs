use std::sync::atomic::{AtomicU32, Ordering};

use super::*;

fn unavailable() -> BackendError {
    BackendError::NotExecuted {
        source: "the Backend is unavailable".into(),
    }
}

/// A read that fails `failures` times and then answers `7`, with how many times it was asked.
async fn reading(failures: u32) -> (Result<u32, BackendError>, u32) {
    let asked = AtomicU32::new(0);
    let answer = read_once_more(|| async {
        if asked.fetch_add(1, Ordering::SeqCst) < failures {
            Err(unavailable())
        } else {
            Ok(7)
        }
    })
    .await;
    (answer, asked.load(Ordering::SeqCst))
}

#[tokio::test]
async fn a_read_that_answers_is_asked_once() {
    let (answer, asked) = reading(0).await;

    assert_eq!((answer.expect("the read answers"), asked), (7, 1));
}

#[tokio::test]
async fn a_read_that_failed_once_is_asked_again_and_the_second_answer_is_the_answer() {
    let (answer, asked) = reading(1).await;

    assert_eq!((answer.expect("the second read answers"), asked), (7, 2));
}

#[tokio::test]
async fn a_read_that_failed_twice_is_asked_no_third_time_and_is_the_failure() {
    let (answer, asked) = reading(2).await;

    assert!(
        matches!(answer, Err(BackendError::NotExecuted { .. })),
        "{answer:?}"
    );
    assert_eq!(asked, 2);
}

#[tokio::test]
async fn the_failure_a_second_read_ends_with_is_the_one_told() {
    let asked = AtomicU32::new(0);

    let answer: Result<u32, BackendError> = read_once_more(|| async {
        if asked.fetch_add(1, Ordering::SeqCst) == 0 {
            Err(unavailable())
        } else {
            Err(BackendError::Invalid {
                detail: "the second".to_owned(),
            })
        }
    })
    .await;

    assert!(
        matches!(answer, Err(BackendError::Invalid { ref detail }) if detail == "the second"),
        "{answer:?}"
    );
}
