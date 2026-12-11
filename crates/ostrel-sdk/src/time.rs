//! The time every timer of the SDK reads: a monotonic reading, a wall reading and a wait until a moment, behind
//! one handle that defaults to the runtime's clock and that a program with a clock of its own can replace.
//!
//! A [`TimeSource`] is the whole of what a replacement has to say. The SDK never reads `tokio::time` anywhere
//! else, so a scenario that moves a clock it owns moves every timer of a caller or a Responder that was given it.

use std::fmt;
use std::future::Future;
use std::ops::Add;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use crate::gateway::WallClock;

/// A monotonic reading: how long a [`TimeSource`] has counted since it started. Only readings of one source are
/// comparable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Moment(Duration);

impl Moment {
    /// The moment a source started at.
    pub const START: Self = Self(Duration::ZERO);

    /// The moment `since_start` after the start of the source.
    pub const fn after_start(since_start: Duration) -> Self {
        Self(since_start)
    }

    /// How long after the start of its source this moment is.
    pub const fn since_start(self) -> Duration {
        self.0
    }

    /// This moment `by` later, or nothing if no moment is that far ahead: a reading never passes the horizon, a
    /// span of `u64::MAX` microseconds, which is the largest span the wire holds in whole microseconds, so a
    /// deadline beyond it is no deadline at all.
    pub fn checked_add(self, by: Duration) -> Option<Self> {
        self.0
            .checked_add(by)
            .filter(|ahead| *ahead <= HORIZON)
            .map(Self)
    }

    /// How long after `earlier` this moment is, zero if it is not.
    pub fn saturating_duration_since(self, earlier: Self) -> Duration {
        self.0.saturating_sub(earlier.0)
    }
}

impl Add<Duration> for Moment {
    type Output = Self;

    fn add(self, by: Duration) -> Self {
        self.checked_add(by).unwrap_or(Self(HORIZON))
    }
}

/// The latest moment: [`Moment::checked_add`] goes no further.
const HORIZON: Duration = Duration::from_micros(u64::MAX);

/// The future of a wait, which a source builds lazily: nothing is registered before it is first polled.
pub type Sleep = Pin<Box<dyn Future<Output = ()> + Send>>;

/// A timer that was given up on because its wait came first.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the wait ended before what it bounded did")]
pub struct Elapsed;

/// What a replacement of the runtime's clock says: the readings and the one wait the SDK's timers are made of.
pub trait TimeSource: Send + Sync + 'static {
    /// The monotonic reading now.
    fn now(&self) -> Moment;

    /// The wall time now.
    fn wall(&self) -> SystemTime;

    /// A wait that ends once [`TimeSource::now`] has reached `until`, which has ended at once if it already has.
    /// `wait` names the timer (see [`waits`]), for a source that announces its waits.
    fn sleep_until(&self, until: Moment, wait: &'static str) -> Sleep;
}

/// The names of the SDK's timers, as a [`TimeSource`] is told them.
pub mod waits {
    /// A call stream that carried no frame for three keepalive intervals.
    pub const KEEPALIVE_SILENCE: &str = "sdk-keepalive-silence";
    /// A detaching caller waiting for the node to close the stream.
    pub const DETACH_GRACE: &str = "sdk-detach-grace";
    /// The deadline of a keyed call that is submitted again.
    pub const CALL_DEADLINE: &str = "sdk-call-deadline";
    /// The window within which a keyed call is submitted again.
    pub const RESUBMISSION_WINDOW: &str = "sdk-resubmission-window";
    /// The wait between two submissions of a keyed call.
    pub const RESUBMISSION_BACKOFF: &str = "sdk-resubmission-backoff";
    /// The wait before a re-attach.
    pub const REATTACH_BACKOFF: &str = "sdk-reattach-backoff";
    /// The bound of a re-attach by what is left of the call's deadline.
    pub const REATTACH_DEADLINE: &str = "sdk-reattach-deadline";
    /// The bound of a request for an access token.
    pub const TOKEN_REQUEST: &str = "sdk-token-request";
    /// The heartbeat of a Responder's Session, at which the node's silence against the lease is read.
    pub const SESSION_HEARTBEAT: &str = "sdk-session-heartbeat";
    /// The gap before a handler's next progress report is sent.
    pub const SESSION_PROGRESS: &str = "sdk-session-progress";
    /// The drain timeout of a registration.
    pub const SESSION_DRAIN: &str = "sdk-session-drain";
    /// A drained Session waiting for the node to end its side.
    pub const SESSION_SETTLE: &str = "sdk-session-settle";
    /// The wait before a Responder opens a new Session.
    pub const RECONNECT_BACKOFF: &str = "sdk-reconnect-backoff";
    /// The moment a Responder that shut down stops waiting for its handlers.
    pub const RECONNECT_DEADLINE: &str = "sdk-reconnect-deadline";
    /// The time an attempt has left, after which its handler is told its deadline passed.
    pub const HANDLER_DEADLINE: &str = "sdk-handler-deadline";
}

/// The time a client and everything made from it reads. Cloning is cheap and every clone reads the same source.
#[derive(Clone)]
pub struct Time {
    source: Arc<dyn TimeSource>,
    wall: Option<WallClock>,
}

impl fmt::Debug for Time {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Time")
    }
}

impl Default for Time {
    fn default() -> Self {
        Self::runtime()
    }
}

impl Time {
    /// The runtime's clock: tokio's, so a paused runtime pauses it, and the system clock for the wall.
    pub fn runtime() -> Self {
        Self::new(Runtime::started())
    }

    /// The time of `source`.
    pub fn new(source: impl TimeSource) -> Self {
        Self {
            source: Arc::new(source),
            wall: None,
        }
    }

    /// This time with its wall reading replaced by `wall`, which the deadlines of calls are measured against and
    /// which an access token is renewed by.
    #[must_use]
    pub fn with_wall(mut self, wall: WallClock) -> Self {
        self.wall = Some(wall);
        self
    }

    /// The monotonic reading now.
    pub fn now(&self) -> Moment {
        self.source.now()
    }

    /// The wall time now.
    pub fn wall(&self) -> SystemTime {
        match &self.wall {
            Some(wall) => wall(),
            None => self.source.wall(),
        }
    }

    /// The wall reading a token's renewal is measured by, if one was given. Without one a renewal is measured by
    /// the wall time at the start plus what [`Time::now`] has counted since.
    pub(crate) fn given_wall(&self) -> Option<&WallClock> {
        self.wall.as_ref()
    }

    /// A wait of `by`, which ends at once for no time at all.
    pub(crate) fn sleep(&self, wait: &'static str, by: Duration) -> Sleep {
        self.sleep_until(wait, self.now() + by)
    }

    /// A wait until `until`.
    pub(crate) fn sleep_until(&self, wait: &'static str, until: Moment) -> Sleep {
        self.source.sleep_until(until, wait)
    }

    /// `within`, which is complete when `limit` has passed first, or the answer of `within` if it came first.
    pub(crate) async fn timeout<T>(
        &self,
        wait: &'static str,
        limit: Duration,
        within: impl Future<Output = T>,
    ) -> Result<T, Elapsed> {
        let elapsed = self.sleep(wait, limit);
        tokio::select! {
            biased;
            answered = within => Ok(answered),
            () = elapsed => Err(Elapsed),
        }
    }

    /// A tick every `period`, the first at `first`, none of which is made up for after a late one.
    pub(crate) fn interval_at(
        &self,
        wait: &'static str,
        first: Moment,
        period: Duration,
    ) -> Interval {
        Interval {
            time: self.clone(),
            wait,
            next: first,
            period,
        }
    }
}

/// A repeating wait: see [`Time::interval_at`].
pub(crate) struct Interval {
    time: Time,
    wait: &'static str,
    next: Moment,
    period: Duration,
}

impl Interval {
    /// Completes at the next tick, and schedules the one after a whole period past now.
    pub(crate) async fn tick(&mut self) {
        self.time.sleep_until(self.wait, self.next).await;
        self.next = self.time.now() + self.period;
    }

    /// Makes the next tick a whole period from now.
    pub(crate) fn reset(&mut self) {
        self.next = self.time.now() + self.period;
    }
}

/// How far ahead a wait is that no instant is as far ahead as: about thirty years, the horizon of tokio's own
/// timers.
const FAR_FUTURE: Duration = Duration::from_secs(86_400 * 365 * 30);

/// The runtime's clock as a source.
struct Runtime {
    start: tokio::time::Instant,
}

impl Runtime {
    fn started() -> Self {
        Self {
            start: tokio::time::Instant::now(),
        }
    }
}

impl TimeSource for Runtime {
    fn now(&self) -> Moment {
        Moment(tokio::time::Instant::now().saturating_duration_since(self.start))
    }

    fn wall(&self) -> SystemTime {
        SystemTime::now()
    }

    fn sleep_until(&self, until: Moment, _wait: &'static str) -> Sleep {
        let at = self
            .start
            .checked_add(until.0)
            .unwrap_or_else(|| tokio::time::Instant::now() + FAR_FUTURE);
        Box::pin(tokio::time::sleep_until(at))
    }
}

#[cfg(test)]
#[path = "time_test.rs"]
mod time_test;
