//! The fence between a killed responder and the clock: the node has ended the responder's Session, so no frame of
//! it can renew a lease any more.

/// What the node logs where the loop of a Session returns.
const SESSION_ENDED: &str = "\"msg\":\"a session ended";

/// That a killed responder's Session has ended at the node: only [`crate::cluster::Cluster::kill_responder`]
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

/// How many Sessions the node whose log is `lines` has ended.
#[must_use]
pub fn sessions_ended(lines: &[String]) -> usize {
    lines
        .iter()
        .filter(|line| line.contains(SESSION_ENDED))
        .count()
}

/// The ends of the attempt leases of `call_id` in a listing of the attempt lease set with scores, which
/// alternates a member and its score.
#[must_use]
pub fn lease_ends_of(call_id: &str, listing: &[String]) -> Vec<u64> {
    listing
        .chunks_exact(2)
        .filter(|pair| pair.first().is_some_and(|member| member.contains(call_id)))
        .filter_map(|pair| pair.get(1))
        .filter_map(|score| score.trim().parse::<u64>().ok())
        .collect()
}

#[cfg(test)]
#[path = "session_fence_test.rs"]
mod session_fence_test;
