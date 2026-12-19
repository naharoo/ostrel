use ostrel_gateway_proto::canonical_descriptor_set::canonicalize;
use prost_reflect::DescriptorPool;
use prost_reflect::prost::Message as _;
use prost_reflect::prost_types::FileDescriptorSet;

use super::*;
use crate::contract_descriptor::test_support::{ORDERS_FILE, orders_pool};
use crate::pipeline::test_support::{V1, orders_set};

#[test]
fn a_complete_set_links_into_a_pool_of_its_canonical_form() {
    let set = orders_set(V1);

    let linked = link(&set, "acme.orders.v1").expect("the set links");

    assert_eq!(
        (
            linked.canonical(),
            linked
                .pool()
                .get_service_by_name("acme.orders.v1.Orders")
                .is_some(),
        ),
        (&canonicalize(&set).unwrap(), true)
    );
}

#[test]
fn bytes_that_are_not_a_descriptor_set_do_not_link() {
    let bytes = b"not a descriptor set".as_slice();

    assert_eq!(
        link(bytes, "acme.orders.v1").map(|_| ()),
        Err(LinkError::Canonical(canonicalize(bytes).unwrap_err()))
    );
}

#[test]
fn an_empty_descriptor_set_does_not_link() {
    assert_eq!(
        link(&[], "acme.orders.v1").map(|_| ()),
        Err(LinkError::Canonical(CanonicalizeError::NoFiles))
    );
}

#[test]
fn a_set_missing_an_import_does_not_link() {
    let only_orders = FileDescriptorSet {
        file: orders_pool(V1)
            .file_descriptor_protos()
            .filter(|file| file.name() == ORDERS_FILE)
            .cloned()
            .collect(),
    }
    .encode_to_vec();
    let reason = DescriptorPool::decode(canonicalize(&only_orders).unwrap().as_bytes())
        .unwrap_err()
        .to_string();

    assert_eq!(
        link(&only_orders, "acme.orders.v1").map(|_| ()),
        Err(LinkError::Unlinkable { reason })
    );
}

#[test]
fn a_set_without_the_requested_package_does_not_link() {
    assert_eq!(
        link(&orders_set(V1), "acme.billing.v1").map(|_| ()),
        Err(LinkError::PackageNotInSet {
            package: "acme.billing.v1".to_owned(),
        })
    );
}

#[test]
fn link_error_messages_say_what_is_wrong() {
    assert_eq!(
        [
            LinkError::Canonical(CanonicalizeError::NoFiles).to_string(),
            LinkError::Unlinkable {
                reason: "import not found".to_owned(),
            }
            .to_string(),
            LinkError::PackageNotInSet {
                package: "acme.billing.v1".to_owned(),
            }
            .to_string(),
        ],
        [
            "the descriptor set is not valid: descriptor set contains no files",
            "the descriptor set does not link: import not found",
            "no file of the descriptor set has package acme.billing.v1",
        ]
    );
}
