use ostrel_gateway_proto::canonical_descriptor_set::{CanonicalizeError, ContentHashError};
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_registry::op_policy::ClusterPolicy;
use prost::Message as _;

use super::*;
use crate::test_support::{SERVED_CONTRACT, config, op, orders_revision};

fn package() -> ContractPackage {
    "acme.orders.v1".parse().expect("the test package is valid")
}

fn policy() -> ClusterPolicy {
    ClusterPolicy::from_config(&config()).expect("the test cluster policy is valid")
}

/// The canonical descriptor set of the `acme.orders.v1` contract `body`, with the hash it declares.
fn published(body: &str) -> (Vec<u8>, String) {
    let revision = orders_revision(body, 1);
    (
        revision.descriptor_set.to_vec(),
        revision.meta.content_hash.to_string(),
    )
}

fn read(
    descriptor_set: &[u8],
    declared_hash: &str,
) -> Result<ResponderContract, ResponderContractError> {
    ResponderContract::read(&package(), descriptor_set, declared_hash, &policy())
}

/// A well-shaped content hash no descriptor set has, for the sets that are refused before it is compared.
const SOME_HASH: &str = "sha256:0000000000000000000000000000000000000000000000000000000000000000";

#[test]
fn a_canonical_descriptor_set_reads_as_the_contract_it_hashes_to() {
    let (descriptor_set, hash) = published(SERVED_CONTRACT);

    let contract = read(&descriptor_set, &hash).expect("the responder's own contract reads");

    let ops: Vec<&OpId> = contract.descriptors().ops().collect();
    assert_eq!(
        ops,
        vec![
            &op("acme.orders.v1.Orders/Create"),
            &op("acme.orders.v1.Orders/Encrypted"),
            &op("acme.orders.v1.Orders/Guarded"),
            &op("acme.orders.v1.Orders/Lookup"),
            &op("acme.orders.v1.Orders/Patient"),
            &op("acme.orders.v1.Orders/Reporting"),
            &op("acme.orders.v1.Orders/Slow"),
            &op("acme.orders.v1.Orders/Unservable"),
            &op("acme.orders.v1.Orders/Watch"),
        ]
    );
}

#[test]
fn a_descriptor_hash_that_is_not_a_content_hash_is_refused() {
    let (descriptor_set, _) = published(SERVED_CONTRACT);

    let refused = read(&descriptor_set, "md5:beef").expect_err("md5 is not an algorithm");

    assert_eq!(
        refused,
        ResponderContractError::HashNotAContentHash {
            declared: "md5:beef".to_owned(),
            error: ContentHashError::MissingAlgorithmPrefix,
        }
    );
}

#[test]
fn a_descriptor_set_that_does_not_hash_to_its_declared_hash_is_refused() {
    let (descriptor_set, _) = published(SERVED_CONTRACT);
    let (_, other) = published(crate::test_support::ORDERS_CONTRACT);

    let refused = read(&descriptor_set, &other);

    assert!(
        matches!(
            &refused,
            Err(ResponderContractError::HashMismatch { declared, .. })
                if declared.to_string() == other
        ),
        "{refused:?}"
    );
}

#[test]
fn a_descriptor_set_that_is_not_a_descriptor_set_is_refused() {
    let refused = read(b"\xff\xff\xff", SOME_HASH);

    assert!(
        matches!(
            refused,
            Err(ResponderContractError::NotCanonical(
                CanonicalizeError::Decode(_)
            ))
        ),
        "{refused:?}"
    );
}

#[test]
fn a_descriptor_set_without_files_is_refused() {
    let empty = prost_types::FileDescriptorSet::default().encode_to_vec();

    assert_eq!(
        read(&empty, SOME_HASH).expect_err("a set without files has no canonical form"),
        ResponderContractError::NotCanonical(CanonicalizeError::NoFiles)
    );
}

#[test]
fn a_descriptor_set_whose_imports_are_missing_is_refused() {
    let (descriptor_set, _) = published(SERVED_CONTRACT);
    let mut set = prost_types::FileDescriptorSet::decode(descriptor_set.as_slice())
        .expect("a canonical descriptor set decodes");
    set.file
        .retain(|file| file.name.as_deref() != Some("ostrel/options.proto"));
    let orphaned = canonicalize(&set.encode_to_vec()).expect("the remaining files canonicalize");
    let hash = orphaned.content_hash().to_string();

    let refused = read(orphaned.as_bytes(), &hash);

    assert!(
        matches!(refused, Err(ResponderContractError::Unpoolable { .. })),
        "{refused:?}"
    );
}

#[test]
fn a_contract_whose_op_policy_does_not_read_is_refused() {
    let (descriptor_set, hash) = published(crate::test_support::ORDERS_CONTRACT);

    let refused = read(&descriptor_set, &hash);

    assert!(
        matches!(
            refused,
            Err(ResponderContractError::Unreadable(
                ReadContractError::InvalidOptions { .. }
            ))
        ),
        "{refused:?}"
    );
}
