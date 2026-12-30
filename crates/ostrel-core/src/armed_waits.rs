//! Which housekeeping loop is asleep on its wait, for the end-to-end harness's own node binary.
//!
//! A scenario that moves a manual clock to make a loop pass must move it while that loop sleeps: a loop that
//! reads the clock after the move sets its next wait beyond it, and nothing moves the clock again. A pass
//! count says nothing of this, since it is bumped before the loop reads the clock. This module says it: a loop
//! whose wait is announced under a label is asleep from the moment its wait is registered with the clock until
//! the clock reaches it, and each time it goes to sleep its generation rises.

use std::fmt::Display;
use std::future::Future;

use ostrel_backend::types::{ExpiryKind, SweepKind};

#[cfg(feature = "test-clock")]
pub use announcing::{Armed, Instance, Slot, Waits};

/// Whether this build keeps the set of announced loops. Where it does not, a loop instance has no name to make: a
/// composition that names instances only to announce them has nothing to do.
pub const ANNOUNCES_INSTANCES: bool = cfg!(feature = "test-clock");

/// A loop instance that lives as long as this value: while it lives it has an entry of its own in the set of the
/// process, which no other instance of its label shares.
#[cfg(not(feature = "test-clock"))]
#[derive(Debug)]
pub struct Instance;

#[cfg(not(feature = "test-clock"))]
impl Instance {
    /// Awaits `wait`.
    pub async fn announced<F: Future>(&self, wait: F) -> F::Output {
        wait.await
    }
}

/// The label of one instance of a kind of loop that has many at once, such as the keepalive of one call stream.
pub fn instance_label(kind: &str, id: &impl Display) -> String {
    format!("{kind}:{id}")
}

/// The name `<kind>:<id>`, formatted only where it is used: a build without `test-clock` never formats it.
pub fn labelled<'a>(kind: &'a str, id: &'a (impl Display + Sync)) -> impl Display + Sync + 'a {
    Labelled { kind, id }
}

struct Labelled<'a, T> {
    kind: &'a str,
    id: &'a T,
}

impl<T: Display> Display for Labelled<'_, T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}:{}", self.kind, self.id)
    }
}

/// Registers a loop instance named `label` in the set of the process until the value returned is dropped. Two
/// instances of one label are two entries.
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

/// The label of the loop that sweeps every record family the core loop leaves behind, which only tests run.
#[cfg(test)]
pub(crate) const SWEEPER_LABEL: &str = "sweeper";

/// The label of the loop that sweeps one record family.
pub fn sweeper_label(kind: SweepKind) -> impl Display {
    SweeperLabel(kind)
}

struct SweeperLabel(SweepKind);

impl Display for SweeperLabel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "sweeper:{}",
            crate::metrics::sweep_kind_label(self.0)
        )
    }
}

/// The label of the loop that renews the lease of the node.
pub const NODE_LEASE_HEARTBEAT_LABEL: &str = "node-lease-heartbeat";

/// The label of the loop that samples the counts of the cluster.
pub const CLUSTER_SAMPLER_LABEL: &str = "cluster-sampler";

/// The label of the wait that hides what the sampler shows once its deadline passes.
pub const CLUSTER_SAMPLER_DEADLINE_LABEL: &str = "cluster-sampler-deadline";

/// The label of the wait that ends a sampler turn the Backend has not answered by the deadline of its ask.
pub const CLUSTER_SAMPLER_TURN_LABEL: &str = "cluster-sampler-turn";

/// The label of the loop that probes the Backend to keep the readiness of the node current.
pub const BACKEND_PROBE_LABEL: &str = "backend-probe";

/// The label of the loop that passes on a wake a registration did not begin to claim within the hold.
pub const QUEUE_WAKE_HOLD_LABEL: &str = "queue-wake-hold";

/// The kind of the loops that time one retry each: an instance is `retry-timer:<call id>/<branch>`.
pub const RETRY_TIMER_KIND: &str = "retry-timer";

/// The label of the wait a draining node makes while it still accepts connections after it marked itself not
/// ready (`node.ready_grace`).
pub const READY_GRACE_LABEL: &str = "ready-grace";

/// The label of the wait a draining node makes for the grace its streams are given before they are interrupted.
pub const STREAM_DRAIN_GRACE_LABEL: &str = "stream-drain-grace";

/// The label of the loops that send an open call stream its `Keepalive` frames.
pub const KEEPALIVE_LABEL: &str = "keepalive";

/// The label of the loops that claim for an open Session.
pub const SESSION_CLAIM_LABEL: &str = "session-claim";

/// The label of the waits that give up a heartbeat step of a Session the Backend has not answered by the time the
/// next heartbeat is due: an instance is `session-heartbeat-deadline:<session id>`.
pub const SESSION_HEARTBEAT_DEADLINE_LABEL: &str = "session-heartbeat-deadline";

/// The label of the wait an admission makes for the backoff before its next try, one loop for every admission of the
/// node: a scenario that reads it reads it with no other admission in flight.
pub const ADMISSION_BACKOFF_LABEL: &str = "admission-backoff";

/// The label of the loops that read again a call a stream waits on.
pub const ATTACHMENT_POLL_LABEL: &str = "attachment-poll";

/// The label of the loops that read the channels of a stream again between the notifications that wake them: an
/// instance is `stream-poll:<call id>`.
pub const STREAM_POLL_LABEL: &str = "stream-poll";

/// The label of the loops that read again a call an HTTP request waits on, whether a synchronous request or a
/// call resource that is long-polled: an instance is `http-poll:<call id>`.
pub const HTTP_POLL_LABEL: &str = "http-poll";

/// The label of the waits that end what an HTTP request waits for at a bound, `max_sync_wait` or `Prefer: wait`: an
/// instance is `http-hold:<call id>`.
pub const HTTP_HOLD_LABEL: &str = "http-hold";

/// The label of the wait that ends a request body of the HTTP edge at `http.body_read_timeout`, one loop for every
/// body of the edge: a body that arrives whole leaves no entry asleep. The bodies of the token endpoint have a
/// label of their own, so that a token request never moves the entry a scenario reads about a body of the edge.
pub const BODY_READ_LABEL: &str = "body-read";

/// The label of the wait that ends a request body of the token endpoint at `http.body_read_timeout`, one loop for
/// every such body.
pub const TOKEN_BODY_READ_LABEL: &str = "token-body-read";

/// The label of the loops that tell an event stream of the HTTP edge it is still answering: an instance is
/// `http-keepalive:<call id>`.
pub const HTTP_KEEPALIVE_LABEL: &str = "http-keepalive";

/// The label of the marks of the call streams whose watch of their call holds a live subscription: an instance is
/// `call-watch:<call id>`, which exists exactly as long as the subscription does.
pub const CALL_WATCH_LABEL: &str = "call-watch";

/// The label of the loop that serves the requests of registrations to dispatch the calls waiting for their ops.
pub const WAKE_LOOP_LABEL: &str = "wake-queue";

/// The tally of the wake requests a registration queued.
pub const WAKES_REQUESTED: &str = "wakes-requested";

/// The tally of the wake requests the full queue refused.
pub const WAKES_DROPPED: &str = "wakes-dropped";

/// The tally of the wake requests the wake loop served.
pub const WAKES_SERVED: &str = "wakes-served";

/// The kind of the tallies of membership notifications the waiters handled: `membership-handled:<op>`.
pub const MEMBERSHIP_HANDLED_KIND: &str = "membership-handled";

/// Adds one to the tally `name` of the process: a step that has no loop to announce says it happened. Without the
/// `test-clock` feature nothing is counted.
pub fn tally(name: &(dyn Display + Sync)) {
    #[cfg(feature = "test-clock")]
    Waits::process().tally(&name.to_string());
    #[cfg(not(feature = "test-clock"))]
    let _ = name;
}

/// Awaits `wait`, announced as the one loop `label` in the set of the process. Without the `test-clock` feature it
/// only awaits `wait`. A loop that has instances announces through its [`Instance`].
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
    use std::fmt;
    use std::future::Future;
    use std::pin::pin;
    use std::sync::atomic::{AtomicU64, Ordering};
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

    /// The entry of one loop: its label, and the id of the instance, which is 0 for a loop that has no instances.
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
    pub struct Slot {
        pub label: String,
        pub id: u64,
    }

    impl fmt::Display for Slot {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self.id {
                0 => formatter.write_str(&self.label),
                id => write!(formatter, "{}#{id}", self.label),
            }
        }
    }

    type Loops = Arc<Mutex<BTreeMap<Slot, Armed>>>;

    /// The announced loops of a set, which a process shares.
    #[derive(Debug, Default)]
    pub struct Waits {
        loops: Loops,
        instances: AtomicU64,
        tallies: Mutex<BTreeMap<String, u64>>,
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

        /// Every loop announced so far, by entry.
        pub fn snapshot(&self) -> BTreeMap<Slot, Armed> {
            lock(&self.loops).clone()
        }

        /// Adds one to the tally `name`.
        pub fn tally(&self, name: &str) {
            *lock(&self.tallies).entry(name.to_owned()).or_default() += 1;
        }

        /// Every tally with its count.
        pub fn tallies(&self) -> BTreeMap<String, u64> {
            lock(&self.tallies).clone()
        }

        /// Registers a loop instance named `label`, which has an entry of its own until the value returned is
        /// dropped.
        pub fn instance(&self, label: &str) -> Instance {
            let slot = Slot {
                label: label.to_owned(),
                id: self.instances.fetch_add(1, Ordering::Relaxed) + 1,
            };
            lock(&self.loops).insert(
                slot.clone(),
                Armed {
                    generation: 0,
                    asleep: false,
                },
            );
            Instance {
                loops: Arc::clone(&self.loops),
                slot,
            }
        }

        /// Awaits `wait`, announcing it as the one loop `label` once it is registered with its clock.
        ///
        /// The loop is asleep from then until the clock wakes the wait, which the waker the wait is polled
        /// with notes at the move itself: a reader that sees the move acknowledged sees the loop awake, even
        /// before the loop has run again. A wait woken before it was announced is announced awake.
        pub async fn announced<F: Future>(&self, label: &str, wait: F) -> F::Output {
            let slot = Slot {
                label: label.to_owned(),
                id: 0,
            };
            announce(&self.loops, slot, wait).await
        }
    }

    async fn announce<F: Future>(loops: &Loops, slot: Slot, wait: F) -> F::Output {
        let mut wait = pin!(wait);
        let flare = Arc::new(Flare {
            loops: Arc::clone(loops),
            slot,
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

    /// A loop instance alive in a set: its entry is in the set from its creation until it is dropped, and no
    /// other instance, of its label or any other, shares it.
    #[derive(Debug)]
    pub struct Instance {
        loops: Loops,
        slot: Slot,
    }

    impl Instance {
        /// Awaits `wait`, announcing it as this instance does [`Waits::announced`] a loop.
        pub async fn announced<F: Future>(&self, wait: F) -> F::Output {
            announce(&self.loops, self.slot.clone(), wait).await
        }
    }

    impl Drop for Instance {
        fn drop(&mut self) {
            lock(&self.loops).remove(&self.slot);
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
        slot: Slot,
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
            let armed = loops.entry(self.slot.clone()).or_insert(Armed {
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
                    if let Some(armed) = loops.get_mut(&self.slot) {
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
