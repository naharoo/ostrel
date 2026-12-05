//! The stubs `protoc-gen-ostrel` writes for the example contract `acme.orders.v1`, compiled against
//! the sdk they call: every op shape of the generator is here, so a change that makes a stub stop
//! compiling fails the workspace build instead of a user's.

/// The package a push of the contract names.
pub const PACKAGE: &str = "acme.orders.v1";

/// The message types `prost-build` generates for the contract, which the stubs name their requests,
/// responses and declared errors through.
pub mod pb {
    include!(concat!(env!("OUT_DIR"), "/acme.orders.v1.rs"));
}

include!(concat!(env!("OUT_DIR"), "/acme.orders.v1.ostrel.rs"));

#[cfg(test)]
#[path = "example_contract_test.rs"]
mod example_contract_test;
