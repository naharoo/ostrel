use std::time::Duration;

use ostrel_gateway_proto::identifiers::{GroupName, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1 as wire;

use super::*;
use crate::responder::credits::CapacityError;
use crate::responder::handlers::Handlers;
use crate::responder::labels::InstanceLabelsError;
use crate::responder::test_support::{
    CONTENT_HASH, CREATE, DESCRIPTOR_SET, ISSUE, REG, TRACK, echoing, handlers,
};

fn orders() -> Handlers {
    handlers(vec![echoing(TRACK), echoing(CREATE)])
}

fn draft() -> Draft {
    Draft {
        group: Some("billing".to_owned()),
        capacity: Some(8),
        ..Draft::default()
    }
}

fn op(text: &str) -> OpId {
    text.parse().expect("the test's own op id")
}

#[test]
fn a_draft_that_names_nothing_waits_thirty_seconds_for_its_handlers_to_drain() {
    let draft = Draft::default();

    assert_eq!(draft.drain_timeout, Duration::from_secs(30));
    assert_eq!(draft.group, None);
    assert_eq!(draft.only, None);
    assert_eq!(draft.capacity, None);
    assert_eq!(draft.labels, Vec::<(String, String)>::new());
}

#[test]
fn a_registration_serves_every_op_of_its_handlers_unless_told_to_narrow() {
    let registration = Registration::of(draft(), &orders()).expect("a valid draft");

    assert_eq!(registration.group().as_str(), "billing");
    assert_eq!(registration.ops(), [op(CREATE), op(TRACK)]);
    assert_eq!(registration.capacity().get(), 8);
    assert_eq!(registration.drain_timeout(), Duration::from_secs(30));
    assert!(registration.labels().as_map().is_empty());
}

#[test]
fn a_registration_narrowed_to_a_subset_serves_only_that_subset() {
    let registration = Registration::of(
        Draft {
            only: Some(vec![TRACK.to_owned()]),
            ..draft()
        },
        &orders(),
    )
    .expect("a subset of the handlers");

    assert_eq!(registration.ops(), [op(TRACK)]);
}

#[test]
fn the_ops_of_a_registration_are_in_op_id_order_whatever_order_they_were_named_in() {
    let registration = Registration::of(
        Draft {
            only: Some(vec![TRACK.to_owned(), CREATE.to_owned()]),
            ..draft()
        },
        &orders(),
    )
    .expect("both ops");

    assert_eq!(registration.ops(), [op(CREATE), op(TRACK)]);
}

#[test]
fn a_registration_keeps_the_drain_timeout_and_the_labels_it_was_given() {
    let registration = Registration::of(
        Draft {
            drain_timeout: Duration::from_secs(60),
            labels: vec![("zone".to_owned(), "eu-west-1a".to_owned())],
            ..draft()
        },
        &orders(),
    )
    .expect("a valid draft");

    assert_eq!(registration.drain_timeout(), Duration::from_secs(60));
    assert_eq!(
        registration
            .labels()
            .as_map()
            .get("zone")
            .map(String::as_str),
        Some("eu-west-1a")
    );
}

#[test]
fn a_registration_without_a_group_is_refused() {
    let error = Registration::of(
        Draft {
            group: None,
            ..draft()
        },
        &orders(),
    )
    .expect_err("which group the responder serves in is not guessed");

    assert_eq!(error, RegistrationError::GroupMissing);
    assert_eq!(
        error.to_string(),
        "a responder serves in a group, and none was named"
    );
}

#[test]
fn a_registration_whose_group_is_no_group_name_is_refused() {
    let error = Registration::of(
        Draft {
            group: Some("Billing".to_owned()),
            ..draft()
        },
        &orders(),
    )
    .expect_err("a group name is lowercase");

    let source = "Billing"
        .parse::<GroupName>()
        .expect_err("the test's own unreadable group");
    assert_eq!(
        error,
        RegistrationError::Group {
            group: "Billing".to_owned(),
            source
        }
    );
    assert_eq!(
        error.to_string(),
        format!("`Billing` is no group name: {source}")
    );
}

#[test]
fn a_registration_without_a_capacity_is_refused() {
    let error = Registration::of(
        Draft {
            capacity: None,
            ..draft()
        },
        &orders(),
    )
    .expect_err("how much a responder takes on is not guessed");

    assert_eq!(error, RegistrationError::CapacityMissing);
    assert_eq!(
        error.to_string(),
        "a responder needs a capacity, and none was set"
    );
}

#[test]
fn a_registration_with_a_capacity_of_zero_is_refused() {
    let error = Registration::of(
        Draft {
            capacity: Some(0),
            ..draft()
        },
        &orders(),
    )
    .expect_err("a responder that takes on nothing serves nothing");

    assert_eq!(error, RegistrationError::Capacity(CapacityError::Zero));
    assert_eq!(
        error.to_string(),
        "the capacity is no capacity: a capacity of zero serves no invocation"
    );
}

#[test]
fn a_registration_narrowed_to_no_op_is_refused() {
    let error = Registration::of(
        Draft {
            only: Some(Vec::new()),
            ..draft()
        },
        &orders(),
    )
    .expect_err("a subset of nothing serves nothing");

    assert_eq!(error, RegistrationError::OpsEmpty);
    assert_eq!(error.to_string(), "`only` names no op");
}

#[test]
fn a_registration_narrowed_to_text_that_is_no_op_id_is_refused() {
    let error = Registration::of(
        Draft {
            only: Some(vec!["not an op".to_owned()]),
            ..draft()
        },
        &orders(),
    )
    .expect_err("an op is named by its id");

    let source = "not an op"
        .parse::<OpId>()
        .expect_err("the test's own unreadable op");
    assert_eq!(
        error,
        RegistrationError::OpUnreadable {
            op: "not an op".to_owned(),
            source: source.clone()
        }
    );
    assert_eq!(
        error.to_string(),
        format!("`not an op` is no op id: {source}")
    );
}

#[test]
fn a_registration_narrowed_to_an_op_no_handler_serves_is_refused() {
    let error = Registration::of(
        Draft {
            only: Some(vec!["acme.orders.v1.Orders/Cancel".to_owned()]),
            ..draft()
        },
        &orders(),
    )
    .expect_err("a responder cannot serve an op it has no handler for");

    assert_eq!(
        error,
        RegistrationError::OpNotHandled {
            op: op("acme.orders.v1.Orders/Cancel")
        }
    );
    assert_eq!(
        error.to_string(),
        "the handlers serve no op `acme.orders.v1.Orders/Cancel`"
    );
}

#[test]
fn a_registration_narrowed_to_one_op_named_twice_is_refused() {
    let error = Registration::of(
        Draft {
            only: Some(vec![CREATE.to_owned(), CREATE.to_owned()]),
            ..draft()
        },
        &orders(),
    )
    .expect_err("an op is registered once");

    assert_eq!(error, RegistrationError::OpListedTwice { op: op(CREATE) });
    assert_eq!(
        error.to_string(),
        "`only` names the op `acme.orders.v1.Orders/Create` twice"
    );
}

#[test]
fn a_registration_whose_labels_break_the_bounds_is_refused() {
    let error = Registration::of(
        Draft {
            labels: vec![(String::new(), "eu-west-1a".to_owned())],
            ..draft()
        },
        &orders(),
    )
    .expect_err("a label has a name");

    assert_eq!(
        error,
        RegistrationError::Labels(InstanceLabelsError::EmptyName)
    );
    assert_eq!(error.to_string(), "an instance label has no name");
}

#[test]
fn handlers_of_two_packages_are_refused_as_one_registration() {
    let mixed = handlers(vec![echoing(CREATE), echoing(ISSUE)]);

    let refused = Registration::of(draft(), &mixed).expect_err("two packages are two contracts");

    assert_eq!(
        refused,
        RegistrationError::OpsOfTwoContracts {
            first: "acme.billing.v1".parse().expect("a package"),
            other: "acme.orders.v1".parse().expect("a package"),
        }
    );
    assert_eq!(
        refused.to_string(),
        "the ops of one registration belong to two contracts, `acme.billing.v1` and `acme.orders.v1`"
    );
}

#[test]
fn a_registration_narrowed_to_the_ops_of_one_package_of_mixed_handlers_is_accepted() {
    let mixed = handlers(vec![echoing(CREATE), echoing(ISSUE)]);
    let narrowed = Draft {
        only: Some(vec![CREATE.to_owned()]),
        ..draft()
    };

    let registration = Registration::of(narrowed, &mixed).expect("one package is one contract");

    assert_eq!(registration.ops(), [op(CREATE)]);
}

#[test]
fn the_first_mistake_of_a_draft_is_the_one_reported() {
    let error = Registration::of(
        Draft {
            group: None,
            capacity: None,
            ..draft()
        },
        &orders(),
    )
    .expect_err("two mistakes");

    assert_eq!(error, RegistrationError::GroupMissing);
}

#[test]
fn the_register_frame_of_a_first_registration_names_no_registration_id() {
    let registration = Registration::of(
        Draft {
            only: Some(vec![TRACK.to_owned()]),
            ..draft()
        },
        &orders(),
    )
    .expect("a valid draft");

    assert_eq!(
        registration.to_wire(None),
        wire::Register {
            reg_ref: REG_REF.to_owned(),
            reg_id: String::new(),
            group: "billing".to_owned(),
            ops: vec![TRACK.to_owned()],
            capacity: 8,
            descriptor_set: DESCRIPTOR_SET.to_vec(),
            descriptor_hash: CONTENT_HASH.to_owned(),
            labels: std::collections::HashMap::new(),
        }
    );
}

#[test]
fn the_register_frame_of_a_resumed_registration_names_the_registration_id_it_keeps() {
    let registration = Registration::of(draft(), &orders()).expect("a valid draft");

    let register = registration.to_wire(Some(REG.parse().expect("a registration")));

    assert_eq!(register.reg_id, REG);
    assert_eq!(register.reg_ref, REG_REF);
    assert_eq!(register.ops, [CREATE, TRACK]);
}
