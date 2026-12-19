use ostrel_contract_fixtures::billing_contract::{CONTENT_HASH, DESCRIPTOR_SET};
use ostrel_contract_fixtures::example_contract::DESCRIPTOR_SET as ORDERS_DESCRIPTOR_SET;
use ostrel_gateway_proto::canonical_descriptor_set::canonicalize;
use ostrel_gateway_proto::ostrel::{Collect, Delivery, Dispatch, OpOptions, collect, idempotency};

use super::*;

#[test]
fn a_contract_that_was_not_changed_keeps_the_hash_it_was_generated_with() {
    let same = Contract::of(DESCRIPTOR_SET).expect("the billing contract canonicalises");

    assert_eq!(same.content_hash, CONTENT_HASH);
}

#[test]
fn a_contract_with_one_more_rpc_has_another_hash_and_the_hash_of_the_bytes_it_carries() {
    let changed = Contract::of(DESCRIPTOR_SET)
        .and_then(|contract| contract.with_rpc("Invoices", "Archive"))
        .expect("the billing contract has an Invoices service");

    assert_ne!(changed.content_hash, CONTENT_HASH);
    let rehashed = canonicalize(&changed.descriptor_set).expect("the bytes canonicalise");
    assert_eq!(rehashed.content_hash().as_str(), changed.content_hash);
    assert_eq!(rehashed.as_bytes(), changed.descriptor_set.as_slice());
}

#[test]
fn a_contract_whose_rpc_takes_another_request_has_another_hash() {
    let changed = Contract::of(DESCRIPTOR_SET)
        .and_then(|contract| {
            contract.with_request_type("Invoices", "Issue", ".acme.billing.v1.Invoice")
        })
        .expect("the billing contract has an Invoices/Issue rpc");

    assert_ne!(changed.content_hash, CONTENT_HASH);
}

const ORDER_OPS: [&str; 7] = [
    "Create", "Amend", "Restock", "Cancel", "Reserve", "Track", "Move",
];

fn orders() -> Contract {
    Contract::of(ORDERS_DESCRIPTOR_SET).expect("the orders contract canonicalises")
}

fn reserve_as_a_broadcast(options: &mut OpOptions) {
    options.dispatch = Dispatch::Broadcast.into();
    options.collect = Some(Collect {
        policy: collect::Policy::All.into(),
        quorum: None,
    });
}

#[test]
fn the_options_of_an_op_are_read_as_the_contract_declares_them() {
    let options = orders()
        .op_options("Orders", "Create")
        .expect("Orders/Create exists");

    assert_eq!(options.delivery, i32::from(Delivery::AtLeastOnce));
    assert_eq!(options.dispatch, i32::from(Dispatch::Unspecified));
    assert_eq!(
        options
            .idempotency
            .and_then(|idempotency| idempotency.source),
        Some(idempotency::Source::KeyField("order_id".to_owned()))
    );
}

#[test]
fn a_revision_that_changes_the_dispatch_of_one_op_carries_it_and_every_other_op_keeps_its_options()
{
    let original = orders();

    let changed = original
        .clone()
        .with_op_options("Orders", "Reserve", reserve_as_a_broadcast)
        .expect("Orders/Reserve exists");

    let reserve = changed.op_options("Orders", "Reserve").expect("read back");
    assert_eq!(reserve.dispatch, i32::from(Dispatch::Broadcast));
    assert_eq!(
        reserve.collect,
        Some(Collect {
            policy: collect::Policy::All.into(),
            quorum: None,
        })
    );
    assert_eq!(
        reserve
            .idempotency
            .and_then(|idempotency| idempotency.source),
        Some(idempotency::Source::KeyField("reservation_id".to_owned())),
        "the options the change did not touch stay"
    );
    for op in ORDER_OPS.into_iter().filter(|op| *op != "Reserve") {
        assert_eq!(
            changed.op_options("Orders", op).expect("read back"),
            original.op_options("Orders", op).expect("read back"),
            "Orders/{op} keeps its options"
        );
    }
    assert_ne!(changed.content_hash, original.content_hash);
    let rehashed = canonicalize(&changed.descriptor_set).expect("the bytes canonicalise");
    assert_eq!(rehashed.content_hash().as_str(), changed.content_hash);
}

#[test]
fn a_revision_that_changes_the_options_of_an_op_that_declares_none_gives_it_those_and_no_other_op_changes()
 {
    let original = orders();
    assert_eq!(
        original
            .op_options("Orders", "Move")
            .expect("Orders/Move exists"),
        OpOptions::default(),
        "the contract declares no option for Orders/Move"
    );

    let changed = original
        .clone()
        .with_op_options("Orders", "Move", reserve_as_a_broadcast)
        .expect("Orders/Move exists");

    let moved = changed.op_options("Orders", "Move").expect("read back");
    assert_eq!(moved.dispatch, i32::from(Dispatch::Broadcast));
    assert_eq!(
        moved.collect,
        Some(Collect {
            policy: collect::Policy::All.into(),
            quorum: None,
        })
    );
    for op in ORDER_OPS.into_iter().filter(|op| *op != "Move") {
        assert_eq!(
            changed.op_options("Orders", op).expect("read back"),
            original.op_options("Orders", op).expect("read back"),
            "Orders/{op} keeps its options"
        );
    }
}

#[test]
fn a_revision_that_adds_an_rpc_keeps_the_options_of_every_op_and_the_added_rpc_copies_the_first() {
    let original = orders();

    let changed = original
        .clone()
        .with_rpc("Orders", "Archive")
        .expect("the orders contract has an Orders service");

    for op in ORDER_OPS {
        assert_eq!(
            changed.op_options("Orders", op).expect("read back"),
            original.op_options("Orders", op).expect("read back"),
            "Orders/{op} keeps its options"
        );
    }
    assert_eq!(
        changed.op_options("Orders", "Archive").expect("read back"),
        original.op_options("Orders", "Create").expect("read back")
    );
}

#[test]
fn a_revision_that_changes_a_request_type_keeps_the_options_of_every_op() {
    let original = orders();

    let changed = original
        .clone()
        .with_request_type("Orders", "Create", ".acme.orders.v1.ReserveRequest")
        .expect("Orders/Create exists");

    for op in ORDER_OPS {
        assert_eq!(
            changed.op_options("Orders", op).expect("read back"),
            original.op_options("Orders", op).expect("read back"),
            "Orders/{op} keeps its options"
        );
    }
}

#[test]
fn the_options_of_an_op_the_contract_does_not_have_are_refused_by_name() {
    assert_eq!(
        orders()
            .op_options("Orders", "Nothing")
            .expect_err("no such rpc")
            .to_string(),
        "the contract has no rpc `Orders/Nothing`"
    );
    assert_eq!(
        orders()
            .with_op_options("Nobody", "Do", reserve_as_a_broadcast)
            .expect_err("no such service")
            .to_string(),
        "the contract has no service `Nobody`"
    );
}

#[test]
fn a_service_the_contract_does_not_have_is_named_in_the_error() {
    let refused =
        Contract::of(DESCRIPTOR_SET).and_then(|contract| contract.with_rpc("Nobody", "Do"));

    assert_eq!(
        refused.expect_err("no such service").to_string(),
        "the contract has no service `Nobody`"
    );
}

#[test]
fn an_rpc_the_contract_does_not_have_is_named_in_the_error() {
    let refused = Contract::of(DESCRIPTOR_SET).and_then(|contract| {
        contract.with_request_type("Invoices", "Nothing", ".acme.billing.v1.Invoice")
    });

    assert_eq!(
        refused.expect_err("no such rpc").to_string(),
        "the contract has no rpc `Invoices/Nothing`"
    );
}

#[test]
fn bytes_that_are_no_descriptor_set_are_refused() {
    let refused = Contract::of(&[0xff, 0xff]);

    assert_eq!(
        refused.expect_err("garbage").to_string(),
        "descriptor set does not decode as a google.protobuf.FileDescriptorSet"
    );
}

/// The rpcs of `service` in the contract as (name, client streaming, server streaming).
fn rpcs_of(contract: &Contract, service: &str) -> Vec<(String, bool, bool)> {
    let set = prost_types::FileDescriptorSet::decode(contract.descriptor_set.as_slice())
        .expect("the contract decodes");
    set.file
        .iter()
        .flat_map(|file| &file.service)
        .filter(|declared| declared.name() == service)
        .flat_map(|declared| &declared.method)
        .map(|rpc| {
            (
                rpc.name().to_owned(),
                rpc.client_streaming(),
                rpc.server_streaming(),
            )
        })
        .collect()
}

#[test]
fn a_contract_with_an_rpc_of_each_exchange_pattern_declares_each_with_its_streams_and_no_option() {
    let changed = [
        ("Watch", ExchangePattern::RequestStream),
        ("Upload", ExchangePattern::StreamRequest),
        ("Chat", ExchangePattern::Channel),
        ("Fetch", ExchangePattern::RequestResponse),
    ]
    .into_iter()
    .try_fold(
        Contract::of(DESCRIPTOR_SET).expect("the billing contract canonicalises"),
        |contract, (method, pattern)| contract.with_rpc_of_pattern("Invoices", method, pattern),
    )
    .expect("the billing contract has an Invoices service");

    assert_eq!(
        rpcs_of(&changed, "Invoices"),
        [
            ("Issue".to_owned(), false, false),
            ("Watch".to_owned(), false, true),
            ("Upload".to_owned(), true, false),
            ("Chat".to_owned(), true, true),
            ("Fetch".to_owned(), false, false),
        ]
    );
    assert_eq!(
        changed
            .op_options("Invoices", "Watch")
            .expect("Invoices/Watch exists"),
        OpOptions::default()
    );
    assert_ne!(changed.content_hash, CONTENT_HASH);
}

#[test]
fn an_rpc_of_a_pattern_in_a_service_the_contract_lacks_is_refused() {
    let refused = Contract::of(DESCRIPTOR_SET)
        .and_then(|contract| {
            contract.with_rpc_of_pattern("Missing", "Watch", ExchangePattern::RequestStream)
        })
        .expect_err("the billing contract has no Missing service");

    assert!(matches!(refused, ContractError::NoService(service) if service == "Missing"));
}

#[test]
fn a_contract_whose_service_declares_default_options_reads_them_back_and_changes_its_hash() {
    let original = orders();
    assert_eq!(
        original.service_defaults("Orders").expect("Orders exists"),
        OpOptions::default()
    );

    let changed = original
        .clone()
        .with_service_defaults("Orders", |options| {
            options.progress_interval = Some("7s".to_owned());
        })
        .expect("Orders exists");

    assert_eq!(
        changed
            .service_defaults("Orders")
            .expect("read back")
            .progress_interval,
        Some("7s".to_owned())
    );
    assert_ne!(changed.content_hash, original.content_hash);
    assert_eq!(
        changed.op_options("Orders", "Create").expect("read back"),
        original.op_options("Orders", "Create").expect("read back"),
        "an rpc keeps its own options"
    );
    assert!(matches!(
        original.with_service_defaults("Nobody", |_| ()),
        Err(ContractError::NoService(name)) if name == "Nobody"
    ));
}
