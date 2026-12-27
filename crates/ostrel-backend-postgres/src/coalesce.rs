use std::error::Error;
use std::fmt;
use std::num::NonZeroUsize;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ostrel_backend::{BackendError, Result};
use tokio::sync::oneshot;

use crate::error::PostgresBackendError;

type Run<K, V> =
    dyn Fn(Vec<K>) -> Pin<Box<dyn Future<Output = Result<Vec<Result<V>>>> + Send>> + Send + Sync;

struct Party<K, V> {
    key: K,
    answer: oneshot::Sender<Result<V>>,
}

/// What the parties wait in. Every change of it is one step under the one mutex, so that no step leaves
/// `running` false while a run of batches still owns what is left.
struct Waiting<K, V> {
    parties: Vec<Party<K, V>>,
    running: bool,
}

impl<K, V> Waiting<K, V> {
    /// Adds a party; whether the caller must start the run of batches, which is when none is running.
    fn join(&mut self, party: Party<K, V>) -> bool {
        self.parties.push(party);
        !std::mem::replace(&mut self.running, true)
    }

    /// The next batch, at most `cap` parties; when none waits, the run of batches ends in this same step.
    fn next_batch(&mut self, cap: NonZeroUsize) -> Option<Vec<Party<K, V>>> {
        if self.parties.is_empty() {
            self.running = false;
            return None;
        }
        let size = self.parties.len().min(cap.get());
        Some(self.parties.drain(..size).collect())
    }

    /// The run of batches ended by a panic: the parties left are answered nothing.
    fn abandon(&mut self) {
        self.running = false;
        self.parties.clear();
    }
}

struct Shared<K, V> {
    run: Box<Run<K, V>>,
    cap: NonZeroUsize,
    waiting: Mutex<Waiting<K, V>>,
}

impl<K, V> Shared<K, V> {
    fn waiting(&self) -> MutexGuard<'_, Waiting<K, V>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Runs the reads of its parties in batches: one batch at a time, each made of the parties that waited for the
/// one before, at most `cap` of them. A batch runs on a task of its own, so a party that gives up loses nothing
/// for the others.
pub(crate) struct Coalescer<K, V> {
    shared: Arc<Shared<K, V>>,
}

impl<K, V> Coalescer<K, V>
where
    K: Clone + Send + 'static,
    V: Send + 'static,
{
    /// A coalescer whose batches are `run`, which answers one outcome for each key, in the order of the keys: a
    /// failure of one key is that party's alone, a failure of `run` is every party's.
    pub(crate) fn new<F, Fut>(cap: NonZeroUsize, run: F) -> Self
    where
        F: Fn(Vec<K>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Vec<Result<V>>>> + Send + 'static,
    {
        Self {
            shared: Arc::new(Shared {
                run: Box::new(move |keys| Box::pin(run(keys))),
                cap,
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
        let start = self.shared.waiting().join(Party { key, answer });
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

/// Ends the run of batches when a batch panics: later parties must not wait for a run that never comes.
struct Panicking<'a, K, V> {
    shared: &'a Shared<K, V>,
    finished: bool,
}

impl<K, V> Drop for Panicking<'_, K, V> {
    fn drop(&mut self) {
        if !self.finished {
            self.shared.waiting().abandon();
        }
    }
}

async fn drain<K: Clone, V>(shared: Arc<Shared<K, V>>) {
    let mut guard = Panicking {
        shared: &shared,
        finished: false,
    };
    loop {
        let Some(parties) = shared.waiting().next_batch(shared.cap) else {
            guard.finished = true;
            return;
        };
        let keys: Vec<K> = parties.iter().map(|party| party.key.clone()).collect();
        let outcome = (shared.run)(keys).await;
        answer(parties, outcome);
    }
}

fn answer<K, V>(parties: Vec<Party<K, V>>, outcome: Result<Vec<Result<V>>>) {
    match outcome {
        Ok(values) if values.len() == parties.len() => {
            for (party, value) in parties.into_iter().zip(values) {
                party.answer.send(value).unwrap_or_default();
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
            let failure = Failure::of(error);
            for party in parties {
                party.answer.send(Err(failure.error())).unwrap_or_default();
            }
        }
    }
}

/// The failure a batch ended with, which each of its parties gets a copy of: the same class, the same message,
/// and the same cause, down to the downcast of the crate's own errors and the chain of the others.
enum Failure {
    NotExecuted(Cause),
    Ambiguous(Cause),
    Internal(Cause),
    Rejected(BackendError),
}

impl Failure {
    fn of(error: BackendError) -> Self {
        match error {
            BackendError::NotExecuted { source } => Self::NotExecuted(Cause::of(source)),
            BackendError::Ambiguous { source } => Self::Ambiguous(Cause::of(source)),
            BackendError::Internal { source } => Self::Internal(Cause::of(source)),
            other @ (BackendError::Conflict { .. } | BackendError::Invalid { .. }) => {
                Self::Rejected(other)
            }
        }
    }

    fn error(&self) -> BackendError {
        match self {
            Self::NotExecuted(cause) => BackendError::NotExecuted {
                source: cause.copy(),
            },
            Self::Ambiguous(cause) => BackendError::Ambiguous {
                source: cause.copy(),
            },
            Self::Internal(cause) => BackendError::Internal {
                source: cause.copy(),
            },
            Self::Rejected(BackendError::Conflict { detail }) => BackendError::Conflict {
                detail: detail.clone(),
            },
            Self::Rejected(BackendError::Invalid { detail }) => BackendError::Invalid {
                detail: detail.clone(),
            },
            Self::Rejected(other) => BackendError::Internal {
                source: other.to_string().into(),
            },
        }
    }
}

enum Cause {
    Own(PostgresBackendError),
    Other(Arc<dyn Error + Send + Sync>),
}

impl Cause {
    fn of(source: Box<dyn Error + Send + Sync>) -> Self {
        match source.downcast::<PostgresBackendError>() {
            Ok(own) => Self::Own(*own),
            Err(other) => Self::Other(Arc::from(other)),
        }
    }

    fn copy(&self) -> Box<dyn Error + Send + Sync> {
        match self {
            Self::Own(own) => Box::new(own.clone()),
            Self::Other(other) => Box::new(SharedCause(Arc::clone(other))),
        }
    }
}

/// One cause that several parties hold: it shows the message of the original and continues into its chain.
struct SharedCause(Arc<dyn Error + Send + Sync>);

impl fmt::Debug for SharedCause {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&*self.0, formatter)
    }
}

impl fmt::Display for SharedCause {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&*self.0, formatter)
    }
}

impl Error for SharedCause {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.0.source()
    }
}

#[cfg(test)]
#[path = "coalesce_test.rs"]
mod coalesce_test;
