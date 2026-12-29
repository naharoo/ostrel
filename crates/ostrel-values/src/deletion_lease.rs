use std::time::Duration;

/// The longest a router that dies in the middle of a contract deletion leaves the ops of the contract closed on a
/// shard.
pub const MAX_CLOSURE_LEASE: Duration = Duration::from_mins(30);

/// The most ops a contract deletion across shards closes and looks for calls of.
pub const DELETION_OPS_BUDGET: usize = 32;

/// The pages of calls of one op, of one shard, that the lease of a deletion allows its look for them. A look that
/// needs more outlasts its lease and is refused at the check of the closures as not executed, which is safe.
pub const SCAN_PAGES_PER_OP: u32 = 2;

/// How long a deletion of `ops` ops across `shards` shards holds its closures: the commands it sends before its
/// write run one after another, each bounded by `command_timeout`, up to twice it where the connection must be
/// re-established first: one closing on each shard, [`SCAN_PAGES_PER_OP`] pages of one look for the calls of each op
/// on each shard (a page being one bounded command), one check of each closure, and the write. `None` where that is
/// longer than [`MAX_CLOSURE_LEASE`], as no deletion could then be bounded by a lease that is.
#[must_use]
pub fn deletion_lease(command_timeout: Duration, shards: u16, ops: usize) -> Option<Duration> {
    let shards = u32::from(shards);
    let ops = u32::try_from(ops).ok()?;
    let commands = shards
        .checked_mul(ops.checked_mul(SCAN_PAGES_PER_OP)?.checked_add(2)?)?
        .checked_add(1)?
        .checked_mul(2)?;
    command_timeout
        .checked_mul(commands)
        .filter(|lease| *lease <= MAX_CLOSURE_LEASE)
}

#[cfg(test)]
#[path = "deletion_lease_test.rs"]
mod deletion_lease_test;
