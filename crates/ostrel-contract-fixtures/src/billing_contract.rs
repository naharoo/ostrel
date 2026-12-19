//! The stub the `prost_build` hook of `ostrel-codegen` appends to the module of a second example contract,
//! `acme.billing.v1`, so that the text the hook writes, and a responder serving two protobuf packages, are
//! compiled against the sdk they call.

/// The message types `prost-build` generates for the contract, with the stub the hook appended.
pub mod pb {
    include!(concat!(env!("OUT_DIR"), "/acme.billing.v1.rs"));
}

pub use pb::*;

#[cfg(test)]
#[path = "billing_contract_test.rs"]
mod billing_contract_test;
