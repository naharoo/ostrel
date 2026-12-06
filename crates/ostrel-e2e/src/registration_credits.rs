//! What Redis holds about the credits the registrations of an op advertise, which `members` reads: the entries
//! of the op's members set name the registrations, each registration's hash holds its advertised credits.

const SEPARATOR: char = '\u{1f}';

/// The key of the hash of the registration `entry` of the members set at `members_key` names, which lies under
/// the same prefix as the set.
pub fn registration_key(members_key: &str, op: &str, entry: &str) -> Option<String> {
    let prefix = members_key.strip_suffix(&format!("members:{op}"))?;
    let (_group, reg_id) = entry.split_once(SEPARATOR)?;
    Some(format!("{prefix}reg:{reg_id}"))
}

/// The credits an `HGET` of a registration's `advertised_credits` printed, or none for a registration that is gone.
pub fn parse_credits(stdout: &str) -> Option<u64> {
    stdout.trim().parse().ok()
}

/// How many registrations advertise a credit.
pub fn count_advertising(credits: &[u64]) -> usize {
    credits.iter().filter(|credit| **credit > 0).count()
}

/// Whether `registrations` registrations are listed and at least one of them advertises a credit: a responder that
/// is still running its attempt advertises none, and it must not hold back the wait for the one that serves.
pub fn served(credits: &[u64], registrations: usize) -> bool {
    credits.len() >= registrations && count_advertising(credits) >= 1
}

#[cfg(test)]
#[path = "registration_credits_test.rs"]
mod registration_credits_test;
