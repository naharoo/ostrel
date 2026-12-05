//! The stubs `protoc-gen-ostrel` writes for a third example contract, `acme.shipping.v1`, whose ops set no
//! idempotency key: a node of this release serves them, which it does not do for an op that sets one.

/// The package a push of the contract names.
pub const PACKAGE: &str = "acme.shipping.v1";

/// The message types `prost-build` generates for the contract.
pub mod pb {
    include!(concat!(env!("OUT_DIR"), "/acme.shipping.v1.rs"));
}

include!(concat!(env!("OUT_DIR"), "/acme.shipping.v1.ostrel.rs"));

#[cfg(test)]
#[path = "shipping_contract_test.rs"]
mod shipping_contract_test;
