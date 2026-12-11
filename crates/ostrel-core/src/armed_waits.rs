//! Which housekeeping loop is asleep on its wait, for the end-to-end harness's own node binary.
//!
//! A scenario that moves a manual clock to make a loop pass must move it while that loop sleeps: a loop that
//! reads the clock after the move sets its next wait beyond it, and nothing moves the clock again. A pass
//! count says nothing of this, since it is bumped before the loop reads the clock. This module says it: a loop
//! whose wait is announced under a label is asleep from the moment its wait is registered with the clock until
//! the clock reaches it, and each time it goes to sleep its generation rises.

use std::fmt::Display;
use std::future::Future;

use ostrel_backend::types::ExpiryKind;

#[cfg(feature = "test-clock")]
pub use announcing::{Armed, Instance, Waits};

/// A loop instance that lives as long as this value: while it lives its label is in the set of the process.
#[cfg(not(feature = "test-clock"))]
#[derive(Debug)]
pub struct Instance;

/// The label of one instance of a kind of loop that has many at once, such as the keepalive of one call stream.
pub fn instance_label(kind: &str, id: &impl Display) -> String {
    format!("{kind}:{id}")
}

/// Registers the loop instance `label` in the set of the process until the value returned is dropped.
pub fn instance(label: &(dyn Display + Sync)) -> Instance {
    #[cfg(feature = "test-clock")]
    return Waits::process().instance(&label.to_string());
    #[cfg(not(feature = "test-clock"))]
    {
        let _ = label;
        Instance
    }
}

/// The label of the loop that reaps entries of `kind`.
pub fn reaper_label(kind: ExpiryKind) -> impl Display {
    ReaperLabel(kind)
}

struct ReaperLabel(ExpiryKind);

impl Display for ReaperLabel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "reaper:{}",
            crate::metrics::expiry_kind_label(self.0)
        )
    }
}

/// The label of the loop that sweeps the records the core loop leaves behind.
pub const SWEEPER_LABEL: &str = "sweeper";

/// The label of the loop that renews the lease of the node.
pub const NODE_LEASE_HEARTBEAT_LABEL: &str = "node-lease-heartbeat";

/// The label of the loop that probes the Backend to keep the readiness of the node current.
pub const BACKEND_PROBE_LABEL: &str = "backend-probe";

/// The label of the loop that passes on a wake a registration did not begin to claim within the hold.
pub const QUEUE_WAKE_HOLD_LABEL: &str = "queue-wake-hold";

/// The kind of the loops that time one retry each: an instance is `retry-timer:<call id>/<branch>#<n>`, `n`
/// the number of the arming, so a timer that a later arming replaced cannot take its replacement's entry away.
pub const RETRY_TIMER_KIND: &str = "retry-timer";

/// The label of the loops that send an open call stream its `Keepalive` frames.
pub const KEEPALIVE_LABEL: &str = "keepalive";

/// The label of the loops that claim for an open Session.
pub const SESSION_CLAIM_LABEL: &str = "session-claim";

/// The label of the loops that read again a call a stream waits on.
pub const ATTACHMENT_POLL_LABEL: &str = "attachment-poll";

/// Awaits `wait`, announced under `label` in the set of the process. Without the `test-clock` feature it only
/// awaits `wait`.
pub async fn announced<F: Future>(label: &(dyn Display + Sync), wait: F) -> F::Output {
    #[cfg(feature = "test-clock")]
    return Waits::process().announced(&label.to_string(), wait).await;
    #[cfg(not(feature = "test-clock"))]
    {
        let _ = label;
        wait.await
    }
}

#[cfg(feature = "test-clock")]
mod announcing {
    use std::collections::BTreeMap;
    use std::future::Future;
    use std::pin::pin;
    use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
    use std::task::{Context, Wake, Waker};

    /// One announced loop, as the process last saw it.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Armed {
        /// How many times the loop has gone to sleep.
        pub generation: u64,
        /// Whether its wait is registered with the clock and the clock has not reached it.
        pub asleep: bool,
    }

    type Loops = Arc<Mutex<BTreeMap<String, Armed>>>;

    /// The announced loops of a set, which a process shares.
    #[derive(Debug, Default)]
    pub struct Waits {
        loops: Loops,
    }

    impl Waits {
        pub fn new() -> Self {
            Self::default()
        }

        /// The set of this process.
        pub fn process() -> &'static Self {
            static PROCESS: LazyLock<Waits> = LazyLock::new(Waits::new);
            &PROCESS
        }

        /// Every loop announced so far, by label.
        pub fn snapshot(&self) -> BTreeMap<String, Armed> {
            lock(&self.loops).clone()
        }

        /// Registers a loop instance under `label` until the value returned is dropped.
        pub fn instance(&self, label: &str) -> Instance {
            lock(&self.loops).entry(label.to_owned()).or_insert(Armed {
                generation: 0,
                asleep: false,
            });
            Instance {
                loops: Arc::clone(&self.loops),
                label: label.to_owned(),
            }
        }

        /// Awaits `wait`, announcing it under `label` once it is registered with its clock.
        ///
        /// The loop is asleep from then until the clock wakes the wait, which the waker the wait is polled
        /// with notes at the move itself: a reader that sees the move acknowledged sees the loop awake, even
        /// before the loop has run again. A wait woken before it was announced is announced awake.
        pub async fn announced<F: Future>(&self, label: &str, wait: F) -> F::Output {
            let mut wait = pin!(wait);
            let flare = Arc::new(Flare {
                loops: Arc::clone(&self.loops),
                label: label.to_owned(),
                state: Mutex::new(Sleep::Unannounced),
                inner: Mutex::new(None),
            });
            let _announcement = Announcement { flare: &flare };
            std::future::poll_fn(|context| {
                *lock(&flare.inner) = Some(context.waker().clone());
                let waker = Waker::from(Arc::clone(&flare));
                let polled = wait.as_mut().poll(&mut Context::from_waker(&waker));
                if polled.is_pending() {
                    flare.announce();
                } else {
                    flare.finished();
                }
                polled
            })
            .await
        }
    }

    /// A loop instance alive in a set: its label is in the set from its creation until it is dropped.
    #[derive(Debug)]
    pub struct Instance {
        loops: Loops,
        label: String,
    }

    impl Drop for Instance {
        fn drop(&mut self) {
            lock(&self.loops).remove(&self.label);
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Sleep {
        Unannounced,
        Asleep,
        WokenBeforeAnnounced,
        Over,
    }

    struct Flare {
        loops: Loops,
        label: String,
        state: Mutex<Sleep>,
        inner: Mutex<Option<Waker>>,
    }

    impl Flare {
        fn announce(&self) {
            let mut loops = lock(&self.loops);
            let mut state = lock(&self.state);
            let asleep = match *state {
                Sleep::Unannounced => true,
                Sleep::WokenBeforeAnnounced => false,
                Sleep::Asleep | Sleep::Over => return,
            };
            let armed = loops.entry(self.label.clone()).or_insert(Armed {
                generation: 0,
                asleep: false,
            });
            armed.generation += 1;
            armed.asleep = asleep;
            *state = if asleep { Sleep::Asleep } else { Sleep::Over };
        }

        fn woken(&self) {
            let mut loops = lock(&self.loops);
            let mut state = lock(&self.state);
            match *state {
                Sleep::Unannounced => *state = Sleep::WokenBeforeAnnounced,
                Sleep::Asleep => {
                    if let Some(armed) = loops.get_mut(&self.label) {
                        armed.asleep = false;
                    }
                    *state = Sleep::Over;
                }
                Sleep::WokenBeforeAnnounced | Sleep::Over => {}
            }
        }

        fn finished(&self) {
            let mut state = lock(&self.state);
            if *state == Sleep::Asleep {
                drop(state);
                self.woken();
            } else if *state == Sleep::Unannounced {
                *state = Sleep::Over;
            }
        }
    }

    impl Wake for Flare {
        fn wake(self: Arc<Self>) {
            self.wake_by_ref();
        }

        fn wake_by_ref(self: &Arc<Self>) {
            self.woken();
            let waker = lock(&self.inner).clone();
            if let Some(waker) = waker {
                waker.wake();
            }
        }
    }

    struct Announcement<'a> {
        flare: &'a Flare,
    }

    impl Drop for Announcement<'_> {
        fn drop(&mut self) {
            self.flare.finished();
        }
    }

    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(all(test, feature = "test-clock"))]
#[path = "armed_waits_test.rs"]
mod armed_waits_test;
