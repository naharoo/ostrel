//! A fourth example contract, `acme.broadcast.v1`, whose ops are Broadcasts. The fixtures crate carries no generated
//! stub of it: the contract is its messages, its descriptor set and the ids of its ops.

/// The package a push of the contract names.
pub const PACKAGE: &str = "acme.broadcast.v1";

/// The message types `prost-build` generates for the contract.
pub mod pb {
    include!(concat!(env!("OUT_DIR"), "/acme.broadcast.v1.rs"));
}

/// The canonical descriptor set of the contract.
pub const DESCRIPTOR_SET: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/acme.broadcast.v1.descriptor"));

/// The content hash of [`DESCRIPTOR_SET`], which a responder registers the contract by.
pub const CONTENT_HASH: &str = include_str!(concat!(env!("OUT_DIR"), "/acme.broadcast.v1.hash"));

/// The ids of the ops of the contract.
pub struct Notices;

impl Notices {
    /// Collects from every group.
    pub const ANNOUNCE: &'static str = "acme.broadcast.v1.Notices/Announce";
    /// Collects the first `OK`.
    pub const PROBE: &'static str = "acme.broadcast.v1.Notices/Probe";
    /// Collects a quorum of two.
    pub const CONFIRM: &'static str = "acme.broadcast.v1.Notices/Confirm";
    /// Collects from every group and delivers each branch at least once.
    pub const REPLICATE: &'static str = "acme.broadcast.v1.Notices/Replicate";
    /// Collects from every group and retries a Broadcast that found no group.
    pub const REMIND: &'static str = "acme.broadcast.v1.Notices/Remind";
    /// Collects from every group and retries an admission that was throttled.
    pub const ALERT: &'static str = "acme.broadcast.v1.Notices/Alert";
}

#[cfg(test)]
#[path = "broadcast_contract_test.rs"]
mod broadcast_contract_test;
