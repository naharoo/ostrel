//! What Redis holds about the credits the registrations of an op advertise, which `members` reads: the entries
//! of the op's members set name the registrations, each registration's hash holds its advertised credits.

use std::collections::BTreeSet;

const SEPARATOR: char = '\u{1f}';

/// The key of the hash of the registration `entry` of the members set at `members_key` names, which lies under
/// the same prefix as the set.
pub fn registration_key(members_key: &str, op: &str, entry: &str) -> Option<String> {
    let prefix = members_key.strip_suffix(&format!("members:{op}"))?;
    let (_group, reg_id) = entry.split_once(SEPARATOR)?;
    Some(format!("{prefix}reg:{reg_id}"))
}

/// The group a members set `entry` names.
pub fn registration_group(entry: &str) -> Option<&str> {
    entry.split_once(SEPARATOR).map(|(group, _reg_id)| group)
}

/// The id of the registration a members set `entry` names, which the entry holds after its group.
pub fn registration_id(entry: &str) -> Option<&str> {
    entry.split_once(SEPARATOR).map(|(_group, reg_id)| reg_id)
}

/// The credits and the lease of one registration, as its hash holds them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Registration {
    pub credits: u64,
    /// The Backend time, in microseconds, at which the lease ends.
    pub expires_at: u64,
}

impl Registration {
    /// Whether the lease is still running at the Backend time `now`: the registrations of the members set are
    /// listed until the Backend removes them, which is not at the instant their lease ends.
    pub fn is_live_at(&self, now: u64) -> bool {
        self.expires_at > now
    }
}

/// The number an `HGET` printed, or none for a field that is gone.
pub fn parse_number(stdout: &str) -> Option<u64> {
    stdout.trim().parse().ok()
}

/// How many registrations whose lease is live at `now` advertise a credit.
pub fn count_advertising(registrations: &[Registration], now: u64) -> usize {
    registrations
        .iter()
        .filter(|registration| registration.is_live_at(now) && registration.credits > 0)
        .count()
}

/// Whether `wanted` registrations are live and at least one of them advertises a credit: a responder that is still
/// running its attempt advertises none, and it must not hold back the wait for the one that serves.
pub fn served(registrations: &[Registration], wanted: usize, now: u64) -> bool {
    let live = registrations
        .iter()
        .filter(|registration| registration.is_live_at(now))
        .count();
    live >= wanted && count_advertising(registrations, now) >= 1
}

/// The Sessions in `after` that did not hold a registration in `before`, in order: a registration whose lease
/// lapsed is bound again by a reconnecting responder under a Session of its own, so a jump of the clock that a
/// registration survives leaves none.
pub fn new_sessions(before: &BTreeSet<String>, after: &BTreeSet<String>) -> Vec<String> {
    after.difference(before).cloned().collect()
}

/// Whether `wanted` registrations hold a lease that ends at `floor` or later: a lease renewed by a heartbeat after
/// the clock reached the instant `floor` was computed from.
pub fn renewed(registrations: &[Registration], floor: u64, wanted: usize) -> bool {
    registrations
        .iter()
        .filter(|registration| registration.expires_at >= floor)
        .count()
        >= wanted
}

#[cfg(test)]
#[path = "registration_credits_test.rs"]
mod registration_credits_test;
