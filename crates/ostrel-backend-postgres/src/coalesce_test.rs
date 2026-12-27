use std::error::Error;
use std::fmt;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ostrel_backend::BackendError;
use tokio::sync::Notify;

use super::{Coalescer, Panicking, Party, Shared, Waiting};
use crate::error::PostgresBackendError;

type Batches = Arc<Mutex<Vec<Vec<u32>>>>;

fn cap(size: usize) -> NonZeroUsize {
    NonZeroUsize::new(size).unwrap()
}

fn doubling(batches: &Batches) -> Coalescer<u32, u32> {
    let batches = Arc::clone(batches);
    Coalescer::new(cap(64), move |keys: Vec<u32>| {
        batches.lock().unwrap().push(keys.clone());
        async move { Ok(keys.iter().map(|key| Ok(key * 2)).collect()) }
    })
}

/// A coalescer whose batch holding the key 1 starts, tells `started` and then waits for `held`.
fn holding_the_first(
    size: usize,
    batches: &Batches,
    held: &Arc<Notify>,
    started: &Arc<Notify>,
) -> Coalescer<u32, u32> {
    let (batches, held, started) = (Arc::clone(batches), Arc::clone(held), Arc::clone(started));
    Coalescer::new(cap(size), move |keys: Vec<u32>| {
        let (batches, held, started) = (
            Arc::clone(&batches),
            Arc::clone(&held),
            Arc::clone(&started),
        );
        async move {
            batches.lock().unwrap().push(keys.clone());
            if keys == [1] {
                started.notify_one();
                held.notified().await;
            }
            Ok(keys.into_iter().map(Ok).collect())
        }
    })
}

#[tokio::test]
async fn parties_that_arrive_together_are_one_batch_and_each_is_answered_its_own_value() {
    let batches = Batches::default();
    let coalescer = doubling(&batches);

    let (a, b, c) = tokio::join!(coalescer.get(1), coalescer.get(2), coalescer.get(3));

    assert_eq!((a.unwrap(), b.unwrap(), c.unwrap()), (2, 4, 6));
    assert_eq!(*batches.lock().unwrap(), vec![vec![1, 2, 3]]);
}

#[tokio::test]
async fn parties_that_arrive_while_a_batch_runs_are_the_next_batch() {
    let batches = Batches::default();
    let held = Arc::new(Notify::new());
    let started = Arc::new(Notify::new());
    let coalescer = holding_the_first(64, &batches, &held, &started);

    let first = coalescer.get(1);
    let rest = async {
        started.notified().await;
        let later = tokio::join!(coalescer.get(2), coalescer.get(3), async {
            held.notify_one();
        });
        (later.0, later.1)
    };
    let (first, (second, third)) = tokio::join!(first, rest);

    assert_eq!((first.unwrap(), second.unwrap(), third.unwrap()), (1, 2, 3));
    assert_eq!(*batches.lock().unwrap(), vec![vec![1], vec![2, 3]]);
}

#[tokio::test]
async fn a_batch_holds_at_most_the_cap_and_the_rest_wait_for_the_next() {
    let batches = Batches::default();
    let held = Arc::new(Notify::new());
    let started = Arc::new(Notify::new());
    let coalescer = holding_the_first(2, &batches, &held, &started);

    let first = coalescer.get(1);
    let rest = async {
        started.notified().await;
        let later = tokio::join!(
            coalescer.get(2),
            coalescer.get(3),
            coalescer.get(4),
            coalescer.get(5),
            async { held.notify_one() },
        );
        (later.0, later.1, later.2, later.3)
    };
    let (first, (b, c, d, e)) = tokio::join!(first, rest);

    let answers: Vec<u32> = [first, b, c, d, e]
        .into_iter()
        .map(Result::unwrap)
        .collect();
    assert_eq!(answers, vec![1, 2, 3, 4, 5]);
    assert_eq!(
        *batches.lock().unwrap(),
        vec![vec![1], vec![2, 3], vec![4, 5]]
    );
}

#[tokio::test]
async fn a_failed_batch_fails_every_party_with_its_class() {
    let coalescer: Coalescer<u32, u32> = Coalescer::new(cap(8), |_keys: Vec<u32>| async {
        Err(BackendError::Ambiguous {
            source: "the server went quiet".into(),
        })
    });

    let (a, b) = tokio::join!(coalescer.get(1), coalescer.get(2));

    for failure in [a.unwrap_err(), b.unwrap_err()] {
        assert!(
            matches!(&failure, BackendError::Ambiguous { source } if source.to_string() == "the server went quiet")
        );
    }
}

#[tokio::test]
async fn a_failed_batch_keeps_the_crates_own_cause_so_that_it_downcasts() {
    let within = Duration::from_secs(2);
    let coalescer: Coalescer<u32, u32> =
        Coalescer::new(cap(8), move |_keys: Vec<u32>| async move {
            Err(BackendError::NotExecuted {
                source: Box::new(PostgresBackendError::CommandUnanswered { within }),
            })
        });

    let (a, b) = tokio::join!(coalescer.get(1), coalescer.get(2));

    for failure in [a.unwrap_err(), b.unwrap_err()] {
        assert!(
            matches!(&failure, BackendError::NotExecuted { source }
                if source.downcast_ref::<PostgresBackendError>()
                    == Some(&PostgresBackendError::CommandUnanswered { within })),
            "{failure:?}"
        );
    }
}

#[derive(Debug)]
struct Outer(std::io::Error);

impl fmt::Display for Outer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the read failed")
    }
}

impl Error for Outer {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.0)
    }
}

#[tokio::test]
async fn a_failed_batch_keeps_the_message_and_the_chain_of_any_other_cause() {
    let coalescer: Coalescer<u32, u32> = Coalescer::new(cap(8), |_keys: Vec<u32>| async {
        Err(BackendError::Internal {
            source: Box::new(Outer(std::io::Error::other("the socket closed"))),
        })
    });

    let (a, b) = tokio::join!(coalescer.get(1), coalescer.get(2));

    for failure in [a.unwrap_err(), b.unwrap_err()] {
        let BackendError::Internal { source } = &failure else {
            panic!("{failure:?}");
        };
        assert_eq!(source.to_string(), "the read failed");
        assert_eq!(
            source.source().map(ToString::to_string).as_deref(),
            Some("the socket closed")
        );
    }
}

#[tokio::test]
async fn a_party_whose_own_value_failed_fails_alone() {
    let coalescer: Coalescer<u32, u32> = Coalescer::new(cap(8), |keys: Vec<u32>| async move {
        Ok(keys
            .into_iter()
            .map(|key| {
                if key == 2 {
                    Err(BackendError::Internal {
                        source: "the record of 2 cannot be read".into(),
                    })
                } else {
                    Ok(key)
                }
            })
            .collect())
    });

    let (a, b, c) = tokio::join!(coalescer.get(1), coalescer.get(2), coalescer.get(3));

    assert_eq!((a.unwrap(), c.unwrap()), (1, 3));
    assert!(matches!(b, Err(BackendError::Internal { .. })));
}

#[tokio::test]
async fn a_batch_that_answers_the_wrong_number_of_values_is_an_internal_error() {
    let coalescer: Coalescer<u32, u32> =
        Coalescer::new(cap(8), |_keys: Vec<u32>| async { Ok(vec![Ok(1)]) });

    let (a, b) = tokio::join!(coalescer.get(1), coalescer.get(2));

    assert!(matches!(a, Err(BackendError::Internal { .. })));
    assert!(matches!(b, Err(BackendError::Internal { .. })));
}

#[tokio::test]
async fn a_party_that_joined_a_batch_and_gave_up_loses_nothing_for_the_others() {
    let batches = Batches::default();
    let held = Arc::new(Notify::new());
    let started = Arc::new(Notify::new());
    let coalescer = holding_the_first(64, &batches, &held, &started);

    tokio::select! {
        _joined = coalescer.get(1) => unreachable!("the batch is held"),
        () = started.notified() => {}
    }
    let (kept, ()) = tokio::join!(coalescer.get(2), async { held.notify_one() });

    assert_eq!(kept.unwrap(), 2);
    assert_eq!(*batches.lock().unwrap(), vec![vec![1], vec![2]]);
}

#[tokio::test]
async fn a_batch_that_panics_fails_its_parties_and_the_next_party_is_served() {
    let coalescer: Coalescer<u32, u32> = Coalescer::new(cap(8), |keys: Vec<u32>| async move {
        assert!(!keys.contains(&1), "the batch of 1 panics");
        Ok(keys.into_iter().map(Ok).collect())
    });

    let failed = coalescer.get(1).await;
    let served = coalescer.get(2).await;

    assert!(matches!(failed, Err(BackendError::NotExecuted { .. })));
    assert_eq!(served.unwrap(), 2);
}

#[tokio::test]
async fn a_coalescer_serves_batches_one_after_another() {
    let batches = Batches::default();
    let coalescer = doubling(&batches);

    assert_eq!(coalescer.get(1).await.unwrap(), 2);
    assert_eq!(coalescer.get(2).await.unwrap(), 4);

    assert_eq!(*batches.lock().unwrap(), vec![vec![1], vec![2]]);
}

fn waiting_party(key: u32) -> Party<u32, u32> {
    Party {
        key,
        answer: tokio::sync::oneshot::channel().0,
    }
}

#[test]
fn a_party_that_joins_when_the_last_batch_found_nobody_starts_the_next_run() {
    let mut waiting: Waiting<u32, u32> = Waiting {
        parties: Vec::new(),
        running: false,
    };
    assert!(waiting.join(waiting_party(1)));
    assert_eq!(waiting.next_batch(cap(8)).map(|batch| batch.len()), Some(1));
    assert!(waiting.next_batch(cap(8)).is_none());

    assert!(waiting.join(waiting_party(2)), "no run is left to serve it");
    assert_eq!(waiting.parties.len(), 1);
    assert!(waiting.running);
}

fn shared_with_a_waiting_party() -> Shared<u32, u32> {
    Shared {
        run: Box::new(|_keys: Vec<u32>| Box::pin(async { Ok(Vec::new()) })),
        cap: cap(8),
        waiting: Mutex::new(Waiting {
            parties: vec![waiting_party(1)],
            running: true,
        }),
    }
}

#[test]
fn a_run_that_ended_normally_leaves_the_parties_that_joined_after_it_alone() {
    let shared = shared_with_a_waiting_party();

    drop(Panicking {
        shared: &shared,
        finished: true,
    });

    assert_eq!(shared.waiting().parties.len(), 1);
    assert!(shared.waiting().running);
}

#[test]
fn a_run_that_was_dropped_unfinished_leaves_nobody_waiting() {
    let shared = shared_with_a_waiting_party();

    drop(Panicking {
        shared: &shared,
        finished: false,
    });

    assert!(shared.waiting().parties.is_empty());
    assert!(!shared.waiting().running);
}

#[test]
fn a_run_that_ended_by_a_panic_leaves_nobody_waiting() {
    let mut waiting: Waiting<u32, u32> = Waiting {
        parties: Vec::new(),
        running: true,
    };
    waiting.parties.push(waiting_party(1));

    waiting.abandon();

    assert!(waiting.parties.is_empty());
    assert!(!waiting.running);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parties_joining_from_many_threads_are_all_answered_and_never_by_two_runs_at_once() {
    let running = Arc::new(AtomicUsize::new(0));
    let most = Arc::new(AtomicUsize::new(0));
    let coalescer = {
        let (running, most) = (Arc::clone(&running), Arc::clone(&most));
        Arc::new(Coalescer::new(cap(3), move |keys: Vec<u32>| {
            let (running, most) = (Arc::clone(&running), Arc::clone(&most));
            async move {
                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                most.fetch_max(now, Ordering::SeqCst);
                tokio::task::yield_now().await;
                running.fetch_sub(1, Ordering::SeqCst);
                Ok(keys.into_iter().map(Ok).collect())
            }
        }))
    };

    let mut readers = Vec::new();
    for key in 0..400_u32 {
        let coalescer = Arc::clone(&coalescer);
        readers.push(tokio::spawn(async move { coalescer.get(key).await }));
    }
    for (key, reader) in (0..400_u32).zip(readers) {
        assert_eq!(reader.await.unwrap().unwrap(), key);
    }

    assert_eq!(most.load(Ordering::SeqCst), 1);
}
