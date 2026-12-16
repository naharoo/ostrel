use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use axum::http::StatusCode;
use axum::response::IntoResponse;
use tokio::sync::Semaphore;

use super::*;

#[tokio::test]
async fn the_node_has_something_to_wait_for_while_a_unit_runs_and_nothing_once_it_is_done() {
    let tasks = WriteTasks::default();
    let gate = Arc::new(Semaphore::new(0));
    let began = Arc::new(Semaphore::new(0));
    let unit = {
        let (tasks, gate, began) = (tasks.clone(), Arc::clone(&gate), Arc::clone(&began));
        tokio::spawn(async move {
            tasks
                .run(async move {
                    began.add_permits(1);
                    gate.acquire().await.unwrap().forget();
                    StatusCode::NO_CONTENT.into_response()
                })
                .await
        })
    };
    began.acquire().await.unwrap().forget();

    let mut idle = pin!(tasks.idle());
    let mut context = Context::from_waker(Waker::noop());
    assert_eq!(idle.as_mut().poll(&mut context), Poll::Pending);

    gate.add_permits(1);
    assert_eq!(unit.await.unwrap().status(), StatusCode::NO_CONTENT);
    idle.await;
}

#[tokio::test]
async fn a_unit_that_panicked_is_answered_as_an_internal_failure_and_is_no_longer_waited_for() {
    let tasks = WriteTasks::default();

    let answer = tasks.run(async { panic!("the write panicked") }).await;

    assert_eq!(answer.status(), StatusCode::INTERNAL_SERVER_ERROR);
    tasks.idle().await;
}
