//! The stubs `protoc-gen-ostrel` writes for a fifth example contract, `acme.passport.v1`, whose ops depend on
//! who the end user of a call is: a quota and a dedup scope that read the user, and a forwarded user token.

/// The package a push of the contract names.
pub const PACKAGE: &str = "acme.passport.v1";

/// The message types `prost-build` generates for the contract.
pub mod pb {
    include!(concat!(env!("OUT_DIR"), "/acme.passport.v1.rs"));
}

include!(concat!(env!("OUT_DIR"), "/acme.passport.v1.ostrel.rs"));

#[cfg(test)]
#[path = "passport_contract_test.rs"]
mod passport_contract_test;
