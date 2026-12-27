use std::sync::{Arc, Mutex};

use ostrel_backend::BackendError;
use tokio::sync::Notify;

use super::Coalescer;

type Batches = Arc<Mutex<Vec<Vec<u32>>>>;

fn doubling(batches: &Batches) -> Coalescer<u32, u32> {
    let batches = Arc::clone(batches);
    Coalescer::new(move |keys: Vec<u32>| {
        batches.lock().unwrap().push(keys.clone());
        async move { Ok(keys.iter().map(|key| key * 2).collect()) }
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
    let coalescer = {
        let (batches, held, started) = (
            Arc::clone(&batches),
            Arc::clone(&held),
            Arc::clone(&started),
        );
        Coalescer::new(move |keys: Vec<u32>| {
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
                Ok(keys)
            }
        })
    };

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
async fn a_failed_batch_fails_every_party_with_its_class() {
    let coalescer: Coalescer<u32, u32> = Coalescer::new(|_keys: Vec<u32>| async {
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
async fn a_batch_that_answers_the_wrong_number_of_values_is_an_internal_error() {
    let coalescer: Coalescer<u32, u32> = Coalescer::new(|_keys: Vec<u32>| async { Ok(vec![1]) });

    let (a, b) = tokio::join!(coalescer.get(1), coalescer.get(2));

    assert!(matches!(a, Err(BackendError::Internal { .. })));
    assert!(matches!(b, Err(BackendError::Internal { .. })));
}

#[tokio::test]
async fn a_party_that_gives_up_loses_nothing_for_the_others() {
    let batches = Batches::default();
    let coalescer = doubling(&batches);

    let abandoned = coalescer.get(1);
    drop(abandoned);
    let kept = coalescer.get(2).await;

    assert_eq!(kept.unwrap(), 4);
}

#[tokio::test]
async fn a_coalescer_serves_batches_one_after_another() {
    let batches = Batches::default();
    let coalescer = doubling(&batches);

    assert_eq!(coalescer.get(1).await.unwrap(), 2);
    assert_eq!(coalescer.get(2).await.unwrap(), 4);

    assert_eq!(*batches.lock().unwrap(), vec![vec![1], vec![2]]);
}
