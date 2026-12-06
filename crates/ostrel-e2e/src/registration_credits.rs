//! What Redis holds about the credits the registrations of an op advertise, which `members` reads: the entries
//! of the op's members set name the registrations, each registration's hash holds its advertised credits.

/// The key of the hash of the registration `entry` of the members set at `members_key` names, which lies under
/// the same prefix as the set.
pub fn registration_key(members_key: &str, op: &str, entry: &str) -> Option<String> {
    let _ = (members_key, op, entry);
    None
}

/// The credits an `HGET` of a registration's `advertised_credits` printed, or none for a registration that is gone.
pub fn parse_credits(stdout: &str) -> Option<u64> {
    let _ = stdout;
    None
}

/// Whether at least one registration advertises a credit.
pub fn advertise_credit(credits: &[u64]) -> bool {
    let _ = credits;
    false
}

#[cfg(test)]
#[path = "registration_credits_test.rs"]
mod registration_credits_test;
