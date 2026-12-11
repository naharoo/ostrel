//! A wait a test holds: it records each sleep it is asked for and ends one only when the test says so.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::{oneshot, watch};

use crate::gateway::test_support::within_real_time;
use crate::gateway::waits::Wait;

struct Asked {
    after: Duration,
    ends: Option<oneshot::Sender<()>>,
}

/// The sleeps one [`Wait`] was asked for, in the order they were asked.
#[derive(Clone)]
pub(crate) struct HandedWait {
    instances: Arc<Mutex<Vec<String>>>,
    asked: Arc<Mutex<Vec<Asked>>>,
    count: Arc<watch::Sender<usize>>,
    held: Arc<watch::Sender<Vec<String>>>,
}

/// The wait of one instance, which is held for as long as the instance holds its wait: dropping the last
/// clone of the wait drops this, which takes the instance off the held ones.
struct Held {
    held: Arc<watch::Sender<Vec<String>>>,
    id: String,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.held.send_modify(|ids| {
            if let Some(at) = ids.iter().position(|id| *id == self.id) {
                ids.remove(at);
            }
        });
    }
}

impl HandedWait {
    pub(crate) fn new() -> Self {
        Self {
            instances: Arc::default(),
            asked: Arc::default(),
            count: Arc::new(watch::channel(0).0),
            held: Arc::new(watch::channel(Vec::new()).0),
        }
    }

    /// The wait to hand to the code under test. Each sleep it is asked for lasts until [`Self::end`].
    pub(crate) fn wait(&self) -> Wait {
        let handed = self.clone();
        self.sleeping(()).with_instances(move |id| {
            handed
                .instances
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(id.clone());
            handed.held.send_modify(|held| held.push(id.clone()));
            handed.sleeping(Held {
                held: Arc::clone(&handed.held),
                id,
            })
        })
    }

    /// The ids of the loop instances that still hold the wait they asked for, in the order they asked.
    pub(crate) fn held_instances(&self) -> Vec<String> {
        self.held.borrow().clone()
    }

    /// Answers once no instance holds the wait it asked for, which is when every wait handed to an instance
    /// has been dropped.
    pub(crate) async fn until_no_instance_holds_its_wait(&self) {
        let mut held = self.held.subscribe();
        within_real_time(
            "the instances of the code under test dropping the waits they were handed",
            held.wait_for(Vec::is_empty),
        )
        .await
        .expect("the handed wait holds its sender");
    }

    /// The ids of the loop instances that asked for a wait of their own, in the order they asked.
    pub(crate) fn instances(&self) -> Vec<String> {
        self.instances
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn sleeping(&self, hold: impl Send + Sync + 'static) -> Wait {
        let handed = self.clone();
        Wait::new(move |after| {
            let _held = &hold;
            let (ends, ended) = oneshot::channel();
            handed.asked().push(Asked {
                after,
                ends: Some(ends),
            });
            handed.count.send_modify(|asked| *asked += 1);
            Box::pin(async move {
                if ended.await.is_err() {
                    std::future::pending::<()>().await;
                }
            })
        })
    }

    /// The durations of the sleeps asked for so far, once there are at least `count` of them.
    pub(crate) async fn asked_at_least(&self, count: usize) -> Vec<Duration> {
        let mut asked = self.count.subscribe();
        within_real_time(
            "the sleeps the code under test asks of the wait it was handed",
            asked.wait_for(|asked| *asked >= count),
        )
        .await
        .expect("the handed wait holds its sender");
        self.durations()
    }

    pub(crate) fn durations(&self) -> Vec<Duration> {
        self.asked().iter().map(|asked| asked.after).collect()
    }

    /// Ends the sleep asked for at `index` (counting from zero).
    pub(crate) fn end(&self, index: usize) {
        let ends = self
            .asked()
            .get_mut(index)
            .and_then(|asked| asked.ends.take())
            .expect("the sleep was asked for and not ended yet");
        ends.send(()).expect("the sleep is still waiting");
    }

    fn asked(&self) -> MutexGuard<'_, Vec<Asked>> {
        self.asked.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
#[path = "handed_waits_test.rs"]
mod handed_waits_test;
