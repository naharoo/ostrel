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
pub(crate) struct Elapsed;

/// The name of a timer, as a [`TimeSource`] is told it: the SDK's own are in [`waits`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Wait(&'static str);

impl Wait {
    /// The timer called `name`.
    pub const fn named(name: &'static str) -> Self {
        Self(name)
    }

    /// The name.
    pub const fn as_str(self) -> &'static str {
        self.0
    }
}

impl fmt::Display for Wait {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

/// What a replacement of the runtime's clock says: the readings and the one wait the SDK's timers are made of.
pub trait TimeSource: Send + Sync + 'static {
    /// The monotonic reading now.
    fn now(&self) -> Moment;

    /// The wall time now.
    fn wall(&self) -> SystemTime;

    /// A wait that ends once [`TimeSource::now`] has reached `until`, which has ended at once if it already has.
    /// `wait` names the timer (see [`waits`]), for a source that announces its waits.
    ///
    /// The wait is lazy: nothing is registered, announced or counted before the future is first polled, because
    /// the SDK builds waits it never polls (the branch of a `select!` whose guard is false).
    fn sleep_until(&self, wait: Wait, until: Moment) -> Sleep;
}

/// The names of the SDK's timers, as a [`TimeSource`] is told them.
pub mod waits {
    use super::Wait;

    /// A call stream that carried no frame for three keepalive intervals.
    pub const KEEPALIVE_SILENCE: Wait = Wait::named("sdk-keepalive-silence");
    /// A detaching caller waiting for the node to close the stream.
    pub const DETACH_GRACE: Wait = Wait::named("sdk-detach-grace");
    /// The deadline of a keyed call that is submitted again.
    pub const CALL_DEADLINE: Wait = Wait::named("sdk-call-deadline");
    /// The window within which a keyed call is submitted again.
    pub const RESUBMISSION_WINDOW: Wait = Wait::named("sdk-resubmission-window");
    /// The wait between two submissions of a keyed call.
    pub const RESUBMISSION_BACKOFF: Wait = Wait::named("sdk-resubmission-backoff");
    /// The bound of a first `Invoke`, `Cancel` or `GetCall` a node accepts and does not answer.
    pub const RPC_ATTEMPT: Wait = Wait::named("sdk-rpc-attempt");
    /// The wait before a re-attach.
    pub const REATTACH_BACKOFF: Wait = Wait::named("sdk-reattach-backoff");
    /// The bound of a re-attach by what is left of the call's deadline.
    pub const REATTACH_DEADLINE: Wait = Wait::named("sdk-reattach-deadline");
    /// The bound of one attempt to open a stream on a call that Ostrel accepted.
    pub const REATTACH_ATTEMPT: Wait = Wait::named("sdk-reattach-attempt");
    /// The bound of one attempt to open a Responder's session.
    pub const SESSION_OPEN: Wait = Wait::named("sdk-session-open");
    /// The bound of the Welcome a node owes the Session it opened.
    pub const SESSION_WELCOME: Wait = Wait::named("sdk-session-welcome");
    /// The bound of a request for an access token.
    pub const TOKEN_REQUEST: Wait = Wait::named("sdk-token-request");
    /// The heartbeat of a Responder's Session, at which the node's silence against the lease is read.
    pub const SESSION_HEARTBEAT: Wait = Wait::named("sdk-session-heartbeat");
    /// The gap before a handler's next progress report is sent.
    pub const SESSION_PROGRESS: Wait = Wait::named("sdk-session-progress");
    /// The backoff before a result the node asked for again is sent again.
    pub const SESSION_RESULT_RETRY: Wait = Wait::named("sdk-session-result-retry");
    /// The drain timeout of a registration.
    pub const SESSION_DRAIN: Wait = Wait::named("sdk-session-drain");
    /// A drained Session waiting for the node to end its side.
    pub const SESSION_SETTLE: Wait = Wait::named("sdk-session-settle");
    /// The wait before a Responder opens a new Session.
    pub const RECONNECT_BACKOFF: Wait = Wait::named("sdk-reconnect-backoff");
    /// The moment a Responder that shut down stops waiting for its handlers.
    pub const RECONNECT_DEADLINE: Wait = Wait::named("sdk-reconnect-deadline");
    /// The wait between two reads of the certificate authority file of a gateway channel.
    pub const AUTHORITY_RELOAD: Wait = Wait::named("sdk-authority-reload");
    /// The time an attempt has left, after which its handler is told its deadline passed.
    pub const HANDLER_DEADLINE: Wait = Wait::named("sdk-handler-deadline");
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
    pub fn with_wall(mut self, wall: impl Fn() -> SystemTime + Send + Sync + 'static) -> Self {
        self.wall = Some(Arc::new(wall));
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
    pub(crate) fn sleep(&self, wait: Wait, by: Duration) -> Sleep {
        self.sleep_until(wait, self.now() + by)
    }

    /// A wait until `until`.
    pub(crate) fn sleep_until(&self, wait: Wait, until: Moment) -> Sleep {
        self.source.sleep_until(wait, until)
    }

    /// `within`, which is complete when `limit` has passed first, or the answer of `within` if it came first.
    pub(crate) async fn timeout<T>(
        &self,
        wait: Wait,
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

    /// A tick every `period`, the first at `first`, none of which is made up for after a missed one.
    pub(crate) fn interval_at(&self, wait: Wait, first: Moment, period: Duration) -> Interval {
        Interval {
            time: self.clone(),
            wait,
            next: first,
            period,
        }
    }
}

/// How late a tick may be woken and still count as on time, as the runtime's own intervals allow: a tick later
/// than this has missed its moment, and the next one is a whole period from the late wake.
const TICK_SKEW: Duration = Duration::from_millis(5);

/// A repeating wait: see [`Time::interval_at`].
pub(crate) struct Interval {
    time: Time,
    wait: Wait,
    next: Moment,
    period: Duration,
}

impl Interval {
    /// Completes at the next tick. The tick after it is a period after the moment this one was due, so ticks fall
    /// at `first + k * period` and a late wake does not move the later ones; a tick woken later than the skew a
    /// runtime allows has missed its moment and the next one is a whole period from the wake.
    pub(crate) async fn tick(&mut self) {
        let due = self.next;
        self.time.sleep_until(self.wait, due).await;
        let now = self.time.now();
        self.next = if now.saturating_duration_since(due) > TICK_SKEW {
            now + self.period
        } else {
            due + self.period
        };
    }

    /// Makes the next tick a whole period from now.
    pub(crate) fn reset(&mut self) {
        self.next = self.time.now() + self.period;
    }
}

/// How far ahead a wait is that no instant is as far ahead as: about thirty years, the horizon of tokio's own
/// timers.
const FAR_FUTURE: Duration = Duration::from_hours(262_800);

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

    fn sleep_until(&self, _wait: Wait, until: Moment) -> Sleep {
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
