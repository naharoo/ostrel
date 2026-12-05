//! The stubs `protoc-gen-ostrel` writes for a second example contract, `acme.billing.v1`, so that a
//! responder serving two protobuf packages is compiled against the sdk it calls.

#[cfg(test)]
#[path = "billing_contract_test.rs"]
mod billing_contract_test;
