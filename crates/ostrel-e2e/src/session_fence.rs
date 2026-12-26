//! The fence between a killed responder and the clock: the node has ended the responder's Session, so no frame of
//! it can renew a lease any more.

use std::collections::BTreeSet;

/// What the node logs where the loop of a Session returns.
const SESSION_ENDED: &str = "\"msg\":\"a session ended";

/// That a killed responder's Session has ended at the node: only [`crate::cluster::Deployment::kill_responder`]
/// makes one, so a jump of the clock that needs the fence cannot be asked for without it.
#[derive(Debug)]
pub struct Ended(());

impl Ended {
    pub(crate) const fn witnessed() -> Self {
        Self(())
    }
}

/// A killed responder whose attempt on `call_id` must lapse in the jump of the clock.
#[derive(Debug, Clone, Copy)]
pub struct Dead<'a> {
    pub(crate) call_id: &'a str,
    _ended: &'a Ended,
}

impl<'a> Dead<'a> {
    #[must_use]
    pub const fn new(ended: &'a Ended, call_id: &'a str) -> Self {
        Self {
            call_id,
            _ended: ended,
        }
    }
}

/// A running attempt on `call_id` that must survive the jump of the clock: its responder is alive, and the
/// heartbeat that renews its registrations rebinds its attempt lease too.
#[derive(Debug, Clone, Copy)]
pub struct Surviving<'a> {
    pub(crate) call_id: &'a str,
    pub(crate) attempts: usize,
}

impl<'a> Surviving<'a> {
    /// The `attempts` running attempts of `call_id`, all of which survive.
    #[must_use]
    pub const fn new(call_id: &'a str, attempts: usize) -> Self {
        Self { call_id, attempts }
    }
}

/// The id of a Session that holds the registrations of an op and has not ended at any node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveSession(pub(crate) String);

impl LiveSession {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The ids of the Sessions the node whose log is `lines` has ended.
#[must_use]
pub fn ended_sessions(lines: &[String]) -> BTreeSet<String> {
    lines
        .iter()
        .filter(|line| line.contains(SESSION_ENDED))
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter_map(|line| {
            line.get("session_id")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .collect()
}

/// Whether the node whose log is `lines` has ended the Session `session`, and not another one.
#[must_use]
pub fn has_ended(lines: &[String], session: &str) -> bool {
    ended_sessions(lines).contains(session)
}

/// The one Session of `registered` that has not ended, or the live Sessions when they are not exactly one.
///
/// # Errors
///
/// The ids of the live Sessions, which are none or several.
pub fn the_one_live_session(
    registered: &BTreeSet<String>,
    ended: &BTreeSet<String>,
) -> Result<LiveSession, Vec<String>> {
    let live: Vec<String> = registered.difference(ended).cloned().collect();
    match <[String; 1]>::try_from(live) {
        Ok([only]) => Ok(LiveSession(only)),
        Err(live) => Err(live),
    }
}

/// The ends of the attempt leases of `call_id` in a listing of the attempt lease set with scores, which
/// alternates a member and its score.
#[must_use]
pub fn lease_ends_of(call_id: &str, listing: &[String]) -> Vec<u64> {
    listing
        .as_chunks::<2>()
        .0
        .iter()
        .filter(|[member, _score]| member.contains(call_id))
        .filter_map(|[_member, score]| score.trim().parse::<u64>().ok())
        .collect()
}

/// The lease end only a rebind made after a jump of the clock can produce, for a jump of `step_micros` made when
/// the clock read `clock_before_micros` and leases of `lease_ttl_micros`.
///
/// A heartbeat ends a lease at the node's clock when it rebinds plus the lease ttl. A rebind made before the jump
/// read a clock below `clock_before_micros` plus the real time between the read and the jump, so it ends below
/// `clock_before_micros + lease_ttl_micros` plus that real time, which is far under `step_micros`; one made after
/// the jump read at least `clock_before_micros + step_micros`, and ends at `clock_before_micros + step_micros +
/// lease_ttl_micros` or later.
#[must_use]
pub fn rebind_floor(clock_before_micros: u64, step_micros: u64, lease_ttl_micros: u64) -> u64 {
    clock_before_micros
        .saturating_add(step_micros)
        .saturating_add(lease_ttl_micros)
}

/// Whether `wanted` of the attempt leases listed in `ends` end at `floor` or later: leases rebound by a heartbeat
/// after the clock reached the instant `floor` was computed from.
#[must_use]
pub fn rebound(ends: &[u64], floor: u64, wanted: usize) -> bool {
    ends.iter().filter(|end| **end >= floor).count() >= wanted
}

#[cfg(test)]
#[path = "session_fence_test.rs"]
mod session_fence_test;
