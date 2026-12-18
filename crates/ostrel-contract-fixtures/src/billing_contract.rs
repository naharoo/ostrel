//! The stubs `protoc-gen-ostrel` writes for a second example contract, `acme.billing.v1`, so that a
//! responder serving two protobuf packages is compiled against the sdk it calls.

/// The message types `prost-build` generates for the contract.
pub mod pb {
    include!(concat!(env!("OUT_DIR"), "/acme.billing.v1.rs"));
}

include!(concat!(env!("OUT_DIR"), "/acme.billing.v1.ostrel.rs"));

#[cfg(test)]
#[path = "billing_contract_test.rs"]
mod billing_contract_test;
