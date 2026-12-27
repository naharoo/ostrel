//! Reads that arrive while another read runs are answered together: the parties that are waiting when a batch
//! ends are the next batch, so a burst costs the batches it spans and never one run per party.

use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ostrel_backend::{BackendError, Result};
use tokio::sync::oneshot;

type Run<K, V> =
    dyn Fn(Vec<K>) -> Pin<Box<dyn Future<Output = Result<Vec<V>>> + Send>> + Send + Sync;

struct Party<K, V> {
    key: K,
    answer: oneshot::Sender<Result<V>>,
}

struct Waiting<K, V> {
    parties: Vec<Party<K, V>>,
    running: bool,
}

struct Shared<K, V> {
    run: Box<Run<K, V>>,
    waiting: Mutex<Waiting<K, V>>,
}

impl<K, V> Shared<K, V> {
    fn waiting(&self) -> MutexGuard<'_, Waiting<K, V>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Runs the reads of its parties in batches: one batch at a time, each made of every party that waited for the
/// one before. A batch runs on a task of its own, so a party that gives up loses nothing for the others.
pub(crate) struct Coalescer<K, V> {
    shared: Arc<Shared<K, V>>,
}

impl<K, V> Coalescer<K, V>
where
    K: Clone + Send + 'static,
    V: Send + 'static,
{
    /// A coalescer whose batches are `run`, which answers one value for each key, in the order of the keys.
    pub(crate) fn new<F, Fut>(run: F) -> Self
    where
        F: Fn(Vec<K>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Vec<V>>> + Send + 'static,
    {
        Self {
            shared: Arc::new(Shared {
                run: Box::new(move |keys| Box::pin(run(keys))),
                waiting: Mutex::new(Waiting {
                    parties: Vec::new(),
                    running: false,
                }),
            }),
        }
    }

    /// The value of `key`, read in the batch that follows this call.
    pub(crate) async fn get(&self, key: K) -> Result<V> {
        let (answer, answered) = oneshot::channel();
        let start = {
            let mut waiting = self.shared.waiting();
            waiting.parties.push(Party { key, answer });
            !std::mem::replace(&mut waiting.running, true)
        };
        if start {
            tokio::spawn(drain(Arc::clone(&self.shared)));
        }
        answered.await.unwrap_or_else(|_unanswered| {
            Err(BackendError::NotExecuted {
                source: "the batch of reads ended without answering".into(),
            })
        })
    }
}

/// Ends the run of batches, whatever ends it: a panic of a batch must not leave later parties waiting for a run
/// that never comes.
struct Draining<'a, K, V>(&'a Shared<K, V>);

impl<K, V> Drop for Draining<'_, K, V> {
    fn drop(&mut self) {
        let mut waiting = self.0.waiting();
        waiting.running = false;
        waiting.parties.clear();
    }
}

async fn drain<K: Clone, V>(shared: Arc<Shared<K, V>>) {
    let _ending = Draining(&shared);
    loop {
        let parties = {
            let mut waiting = shared.waiting();
            if waiting.parties.is_empty() {
                waiting.running = false;
                return;
            }
            std::mem::take(&mut waiting.parties)
        };
        let keys: Vec<K> = parties.iter().map(|party| party.key.clone()).collect();
        let outcome = (shared.run)(keys).await;
        answer(parties, outcome);
    }
}

fn answer<K, V>(parties: Vec<Party<K, V>>, outcome: Result<Vec<V>>) {
    match outcome {
        Ok(values) if values.len() == parties.len() => {
            for (party, value) in parties.into_iter().zip(values) {
                party.answer.send(Ok(value)).unwrap_or_default();
            }
        }
        Ok(_wrong_count) => {
            for party in parties {
                let failure = Err(BackendError::Internal {
                    source: "a batch of reads answered another number of values than it was asked"
                        .into(),
                });
                party.answer.send(failure).unwrap_or_default();
            }
        }
        Err(error) => {
            for party in parties {
                party
                    .answer
                    .send(Err(shared_failure(&error)))
                    .unwrap_or_default();
            }
        }
    }
}

/// The failure every party of a batch gets: the class and the message of the one the batch failed with.
fn shared_failure(error: &BackendError) -> BackendError {
    match error {
        BackendError::NotExecuted { source } => BackendError::NotExecuted {
            source: source.to_string().into(),
        },
        BackendError::Ambiguous { source } => BackendError::Ambiguous {
            source: source.to_string().into(),
        },
        BackendError::Conflict { detail } => BackendError::Conflict {
            detail: detail.clone(),
        },
        BackendError::Invalid { detail } => BackendError::Invalid {
            detail: detail.clone(),
        },
        BackendError::Internal { source } => BackendError::Internal {
            source: source.to_string().into(),
        },
    }
}

#[cfg(test)]
#[path = "coalesce_test.rs"]
mod coalesce_test;
