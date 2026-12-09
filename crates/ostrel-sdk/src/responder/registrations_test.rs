use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_proto::identifiers::{ContractPackage, GroupName, OpId, RegId};
use ostrel_proto::ostrel::gateway::v1 as wire;
use tokio::time::Instant;

use super::*;
use crate::responder::credits::{CapacityError, CreditsError};
use crate::responder::labels::InstanceLabelsError;
use crate::responder::registration::{Draft, RegistrationError};
use crate::responder::test_support::{
    BILLING_CONTENT_HASH, BILLING_DESCRIPTOR_SET, CALL, CONTENT_HASH, CREATE, DESCRIPTOR_SET,
    ISSUE, REG, REG_BILLING, TRACK, attempt, billing_handlers, echoing, handlers,
};

fn orders_draft() -> Draft {
    Draft {
        group: Some("orders-group".to_owned()),
        capacity: Some(4),
        drain_timeout: Duration::from_secs(10),
        ..Draft::default()
    }
}

fn billing_draft() -> Draft {
    Draft {
        group: Some("billing-group".to_owned()),
        capacity: Some(2),
        drain_timeout: Duration::from_secs(60),
        ..Draft::default()
    }
}

fn two_contracts() -> Vec<(Draft, Handlers)> {
    vec![
        (
            orders_draft(),
            handlers(vec![echoing(TRACK), echoing(CREATE)]),
        ),
        (billing_draft(), billing_handlers(vec![echoing(ISSUE)])),
    ]
}

fn held_by_two_contracts() -> Registrations {
    let mut registrations = Registrations::of(two_contracts()).expect("two valid registrations");
    registrations.fresh_registers();
    registrations
        .confirm("registration", reg_id(REG))
        .expect("the first registration was asked for");
    registrations
        .confirm("registration-1", reg_id(REG_BILLING))
        .expect("the second registration was asked for");
    registrations
}

fn reg_id(text: &str) -> RegId {
    text.parse().expect("the test's own registration id")
}

fn op(text: &str) -> OpId {
    text.parse().expect("the test's own op id")
}

fn grant_of(registrations: &mut Registrations) -> Vec<(RegId, NonZeroU32)> {
    registrations.grants(&[])
}

fn credits(number: u32) -> NonZeroU32 {
    NonZeroU32::new(number).expect("the test's own credits")
}

#[test]
fn registrations_of_two_contracts_register_each_with_its_own_reference_group_ops_capacity_and_contract()
 {
    let mut registrations = Registrations::of(two_contracts()).expect("two valid registrations");

    assert_eq!(
        registrations.fresh_registers(),
        vec![
            wire::Register {
                reg_ref: "registration".to_owned(),
                reg_id: String::new(),
                group: "orders-group".to_owned(),
                ops: vec![CREATE.to_owned(), TRACK.to_owned()],
                capacity: 4,
                descriptor_set: DESCRIPTOR_SET.to_vec(),
                descriptor_hash: CONTENT_HASH.to_owned(),
                labels: HashMap::new(),
            },
            wire::Register {
                reg_ref: "registration-1".to_owned(),
                reg_id: String::new(),
                group: "billing-group".to_owned(),
                ops: vec![ISSUE.to_owned()],
                capacity: 2,
                descriptor_set: BILLING_DESCRIPTOR_SET.to_vec(),
                descriptor_hash: BILLING_CONTENT_HASH.to_owned(),
                labels: HashMap::new(),
            },
        ]
    );
    assert_eq!(registrations.len(), 2);
}

#[test]
fn a_second_registration_for_one_contract_in_one_group_is_refused() {
    let declared = vec![
        (orders_draft(), handlers(vec![echoing(CREATE)])),
        (orders_draft(), handlers(vec![echoing(TRACK)])),
    ];

    let error = Registrations::of(declared).expect_err("one contract is registered once per group");

    assert_eq!(
        error,
        RegistrationError::RegistrationRepeated {
            contract: "acme.orders.v1"
                .parse::<ContractPackage>()
                .expect("a package"),
            group: "orders-group".parse::<GroupName>().expect("a group"),
        }
    );
    assert_eq!(
        error.to_string(),
        "the contract `acme.orders.v1` is registered twice in the group `orders-group`"
    );
}

#[test]
fn one_op_in_two_groups_is_two_registrations_each_charged_by_its_own_id() {
    let declared = vec![
        (orders_draft(), handlers(vec![echoing(CREATE)])),
        (
            Draft {
                group: Some("other-group".to_owned()),
                capacity: Some(1),
                ..orders_draft()
            },
            handlers(vec![echoing(CREATE)]),
        ),
    ];
    let mut registrations = Registrations::of(declared).expect("two registrations of one op");
    registrations.fresh_registers();
    registrations.confirm("registration", reg_id(REG));
    registrations.confirm("registration-1", reg_id(REG_BILLING));
    grant_of(&mut registrations);

    let second = registrations.charge(Some(&reg_id(REG_BILLING)), Some(&attempt(CALL, 1)));
    let first = registrations.charge(Some(&reg_id(REG)), Some(&attempt(CALL, 2)));
    let second_again = registrations.charge(Some(&reg_id(REG_BILLING)), Some(&attempt(CALL, 3)));

    assert_eq!((second, first), (Ok(1), Ok(0)));
    assert_eq!(
        second_again,
        Err(ChargeError::Unrequested(CreditsError::Unrequested)),
        "the second registration granted one credit, and the first one's are not its own"
    );
    assert!(registrations.owned_by(&[1], &attempt(CALL, 1)));
    assert!(registrations.owned_by(&[0], &attempt(CALL, 2)));
}

#[test]
fn one_contract_registered_in_two_groups_serving_different_ops_is_allowed() {
    let declared = vec![
        (orders_draft(), handlers(vec![echoing(CREATE)])),
        (
            Draft {
                group: Some("other-group".to_owned()),
                ..orders_draft()
            },
            handlers(vec![echoing(TRACK)]),
        ),
    ];

    let registrations = Registrations::of(declared).expect("two groups of one contract");

    assert_eq!(registrations.len(), 2);
}

#[test]
fn a_registration_that_is_invalid_is_refused_with_its_own_error() {
    let declared = vec![
        (orders_draft(), handlers(vec![echoing(CREATE)])),
        (
            Draft {
                group: None,
                ..billing_draft()
            },
            billing_handlers(vec![echoing(ISSUE)]),
        ),
    ];

    assert_eq!(
        Registrations::of(declared).expect_err("the second names no group"),
        RegistrationError::GroupMissing
    );
}

fn in_registration(
    position: usize,
    group: Option<&str>,
    fault: RegistrationError,
) -> RegistrationError {
    RegistrationError::InRegistration {
        position,
        group: group.map(str::to_owned),
        source: Box::new(fault),
    }
}

fn orders_then(second: Draft, billing: Handlers) -> Vec<(Draft, Handlers)> {
    vec![
        (orders_draft(), handlers(vec![echoing(CREATE)])),
        (second, billing),
    ]
}

#[test]
fn a_second_registration_without_a_group_is_refused_naming_its_position() {
    let declared = orders_then(
        Draft {
            group: None,
            ..billing_draft()
        },
        billing_handlers(vec![echoing(ISSUE)]),
    );

    let error = Registrations::of(declared).expect_err("the second names no group");

    assert_eq!(
        error,
        in_registration(2, None, RegistrationError::GroupMissing)
    );
    assert_eq!(
        error.to_string(),
        "registration 2: a responder serves in a group, and none was named"
    );
}

#[test]
fn a_second_registration_with_a_capacity_of_zero_is_refused_naming_its_position_and_group() {
    let declared = orders_then(
        Draft {
            capacity: Some(0),
            ..billing_draft()
        },
        billing_handlers(vec![echoing(ISSUE)]),
    );

    let error = Registrations::of(declared).expect_err("a capacity of zero");

    assert_eq!(
        error,
        in_registration(
            2,
            Some("billing-group"),
            RegistrationError::Capacity(CapacityError::Zero)
        )
    );
    assert_eq!(
        error.to_string(),
        "registration 2 (group `billing-group`): the capacity is no capacity: a capacity of zero serves no invocation"
    );
}

#[test]
fn a_second_registration_naming_an_op_nothing_handles_is_refused_naming_its_position_and_group() {
    let declared = orders_then(
        Draft {
            only: Some(vec!["acme.billing.v1.Invoices/Void".to_owned()]),
            ..billing_draft()
        },
        billing_handlers(vec![echoing(ISSUE)]),
    );

    assert_eq!(
        Registrations::of(declared).expect_err("an op without a handler"),
        in_registration(
            2,
            Some("billing-group"),
            RegistrationError::OpNotHandled {
                op: op("acme.billing.v1.Invoices/Void")
            }
        )
    );
}

#[test]
fn the_first_registration_that_is_at_fault_is_named_by_its_position() {
    let declared = vec![
        (
            Draft {
                capacity: Some(0),
                ..orders_draft()
            },
            handlers(vec![echoing(CREATE)]),
        ),
        (billing_draft(), billing_handlers(vec![echoing(ISSUE)])),
    ];

    assert_eq!(
        Registrations::of(declared).expect_err("a capacity of zero"),
        in_registration(
            1,
            Some("orders-group"),
            RegistrationError::Capacity(CapacityError::Zero)
        )
    );
}

#[test]
fn of_two_registrations_at_fault_the_first_in_declaration_order_is_reported() {
    let declared = vec![
        (billing_draft(), billing_handlers(vec![echoing(ISSUE)])),
        (
            Draft {
                capacity: Some(0),
                ..orders_draft()
            },
            handlers(vec![echoing(CREATE)]),
        ),
        (
            Draft {
                group: None,
                ..orders_draft()
            },
            handlers(vec![echoing(TRACK)]),
        ),
    ];

    assert_eq!(
        Registrations::of(declared).expect_err("two faults"),
        in_registration(
            2,
            Some("orders-group"),
            RegistrationError::Capacity(CapacityError::Zero)
        )
    );
}

#[test]
fn the_only_registration_of_a_responder_is_refused_without_a_position() {
    let declared = vec![(
        Draft {
            capacity: Some(0),
            ..orders_draft()
        },
        handlers(vec![echoing(CREATE)]),
    )];

    assert_eq!(
        Registrations::of(declared).expect_err("a capacity of zero"),
        RegistrationError::Capacity(CapacityError::Zero)
    );
}

fn two_contracts_labelled(
    orders: &[(&str, &str)],
    billing: &[(&str, &str)],
) -> Vec<(Draft, Handlers)> {
    let labels = |pairs: &[(&str, &str)]| {
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    };
    vec![
        (
            Draft {
                labels: labels(orders),
                ..orders_draft()
            },
            handlers(vec![echoing(CREATE)]),
        ),
        (
            Draft {
                labels: labels(billing),
                ..billing_draft()
            },
            billing_handlers(vec![echoing(ISSUE)]),
        ),
    ]
}

fn labels_of(register: &wire::Register) -> Vec<(String, String)> {
    let mut labels: Vec<_> = register.labels.clone().into_iter().collect();
    labels.sort();
    labels
}

#[test]
fn registrations_that_declare_one_label_key_with_two_values_are_held_and_each_registers_with_its_own()
 {
    let mut registrations = Registrations::of(two_contracts_labelled(
        &[("color", "red"), ("zone", "a")],
        &[("color", "blue")],
    ))
    .expect("a label is declared by the registration that names it");

    let registers = registrations.fresh_registers();

    assert_eq!(
        registers.iter().map(labels_of).collect::<Vec<_>>(),
        vec![
            vec![
                ("color".to_owned(), "red".to_owned()),
                ("zone".to_owned(), "a".to_owned())
            ],
            vec![("color".to_owned(), "blue".to_owned())],
        ]
    );
}

#[test]
fn a_registration_that_declares_more_labels_than_an_instance_may_is_refused_when_it_is_declared() {
    let seventeen: Vec<(String, String)> = (0..17)
        .map(|index| (format!("label-{index:02}"), "v".to_owned()))
        .collect();
    let declared = vec![(
        Draft {
            labels: seventeen,
            ..orders_draft()
        },
        handlers(vec![echoing(CREATE)]),
    )];

    assert_eq!(
        Registrations::of(declared).expect_err("seventeen labels"),
        RegistrationError::Labels(InstanceLabelsError::TooMany { count: 17 })
    );
}

#[test]
fn a_registration_the_node_has_not_answered_is_not_confirmed() {
    let mut registrations = Registrations::of(two_contracts()).expect("two valid registrations");
    registrations.fresh_registers();

    registrations.confirm("registration-1", reg_id(REG_BILLING));

    assert!(!registrations.all_confirmed());
    assert_eq!(grant_of(&mut registrations), Vec::new());
}

#[test]
fn an_answer_to_a_registration_nobody_asked_for_confirms_nothing() {
    let mut registrations = Registrations::of(two_contracts()).expect("two valid registrations");
    registrations.fresh_registers();

    assert_eq!(registrations.confirm("registration-7", reg_id(REG)), None);
}

#[test]
fn every_confirmed_registration_is_granted_its_own_capacity() {
    let mut registrations = held_by_two_contracts();

    assert!(registrations.all_confirmed());
    assert_eq!(
        grant_of(&mut registrations),
        vec![(reg_id(REG), credits(4)), (reg_id(REG_BILLING), credits(2))]
    );
    assert_eq!(grant_of(&mut registrations), Vec::new());
}

#[test]
fn an_invocation_uses_a_credit_of_the_registration_it_names() {
    let mut registrations = held_by_two_contracts();
    grant_of(&mut registrations);

    let billing = registrations.charge(Some(&reg_id(REG_BILLING)), Some(&attempt(CALL, 1)));
    let orders = registrations.charge(Some(&reg_id(REG)), Some(&attempt(CALL, 2)));

    assert_eq!((billing, orders), (Ok(1), Ok(0)));
    assert_eq!(
        registrations.grants(&[attempt(CALL, 1), attempt(CALL, 2)]),
        Vec::new(),
        "each registration holds what it granted less what its own attempts use"
    );
    assert_eq!(
        registrations.grants(&[attempt(CALL, 2)]),
        vec![(reg_id(REG_BILLING), credits(1))],
        "the attempt of orders that is over frees nothing of billing"
    );
}

#[test]
fn a_registration_whose_attempts_finished_is_granted_exactly_those_credits_again() {
    let mut registrations = held_by_two_contracts();
    grant_of(&mut registrations);
    registrations
        .charge(Some(&reg_id(REG)), Some(&attempt(CALL, 1)))
        .expect("orders holds credits");
    registrations
        .charge(Some(&reg_id(REG)), Some(&attempt(CALL, 2)))
        .expect("orders holds credits");

    assert_eq!(
        registrations.grants(&[attempt(CALL, 2)]),
        vec![(reg_id(REG), credits(1))]
    );
}

#[test]
fn an_invocation_of_a_registration_that_holds_no_credit_is_refused() {
    let mut registrations = held_by_two_contracts();
    grant_of(&mut registrations);
    for number in 1..=2 {
        registrations
            .charge(Some(&reg_id(REG_BILLING)), Some(&attempt(CALL, number)))
            .expect("billing holds two credits");
    }

    let error = registrations
        .charge(Some(&reg_id(REG_BILLING)), Some(&attempt(CALL, 3)))
        .expect_err("billing granted no third credit");

    assert_eq!(error, ChargeError::Unrequested(CreditsError::Unrequested));
    assert_eq!(
        registrations.charge(Some(&reg_id(REG)), Some(&attempt(CALL, 4))),
        Ok(0),
        "orders still holds its own"
    );
}

#[test]
fn an_invocation_naming_a_registration_the_responder_does_not_hold_is_charged_to_none() {
    let mut registrations = held_by_two_contracts();
    grant_of(&mut registrations);
    let stranger = reg_id("r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e99");

    assert_eq!(
        registrations.charge(Some(&stranger), Some(&attempt(CALL, 1))),
        Err(ChargeError::Unknown { reg_id: stranger })
    );
    assert_eq!(
        ChargeError::Unknown { reg_id: stranger }.to_string(),
        "the invocation names `r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e99`, which this responder does not hold"
    );
    assert!(!registrations.owned_by(&[0, 1], &attempt(CALL, 1)));
    assert_eq!(
        registrations.grants(&[]),
        Vec::new(),
        "no credit was used, so none is granted again"
    );
}

#[test]
fn an_invocation_naming_no_registration_is_unroutable_when_there_are_several() {
    let mut registrations = held_by_two_contracts();
    grant_of(&mut registrations);

    assert_eq!(
        registrations.charge(None, Some(&attempt(CALL, 1))),
        Err(ChargeError::Unroutable)
    );
    assert_eq!(
        ChargeError::Unroutable.to_string(),
        "the invocation names no registration, and the responder holds several"
    );
}

#[test]
fn an_invocation_naming_no_registration_belongs_to_the_only_registration_there_is() {
    let mut registrations =
        Registrations::of(vec![(orders_draft(), handlers(vec![echoing(CREATE)]))])
            .expect("one valid registration");
    registrations.fresh_registers();
    registrations.confirm("registration", reg_id(REG));
    grant_of(&mut registrations);

    assert_eq!(registrations.charge(None, None), Ok(0));
    assert_eq!(
        registrations.charge(Some(&reg_id(REG)), Some(&attempt(CALL, 1))),
        Ok(0)
    );
}

#[test]
fn a_new_session_holds_no_credit_and_no_confirmation_of_the_old_one() {
    let mut registrations = held_by_two_contracts();
    grant_of(&mut registrations);

    registrations.new_session();

    assert!(!registrations.all_confirmed());
    assert_eq!(
        registrations.unbound_registers(),
        Vec::new(),
        "the registrations the old session confirmed keep their ids"
    );
    registrations.confirm("registration", reg_id(REG));
    registrations.confirm("registration-1", reg_id(REG_BILLING));
    assert_eq!(
        grant_of(&mut registrations),
        vec![(reg_id(REG), credits(4)), (reg_id(REG_BILLING), credits(2))]
    );
}

#[test]
fn a_resumed_session_registers_only_what_it_holds_no_id_for() {
    let mut registrations = Registrations::of(two_contracts()).expect("two valid registrations");
    registrations.fresh_registers();
    registrations.confirm("registration", reg_id(REG));
    registrations.new_session();

    let unbound = registrations.unbound_registers();

    assert_eq!(
        unbound
            .iter()
            .map(|register| (register.reg_ref.as_str(), register.reg_id.as_str()))
            .collect::<Vec<_>>(),
        vec![("registration-1", "")]
    );
    assert_eq!(
        registrations
            .resumed()
            .iter()
            .map(|register| (register.reg_ref.as_str(), register.reg_id.as_str()))
            .collect::<Vec<_>>(),
        vec![("registration", REG)]
    );
}

#[test]
fn a_fresh_registration_forgets_the_ids_the_old_node_gave() {
    let mut registrations = held_by_two_contracts();
    registrations.new_session();

    let fresh = registrations.fresh_registers();

    assert_eq!(
        fresh
            .iter()
            .map(|register| register.reg_id.as_str())
            .collect::<Vec<_>>(),
        vec!["", ""]
    );
    assert_eq!(registrations.resumed(), Vec::new());
}

#[test]
fn a_registration_the_node_holds_is_known_by_its_id() {
    let registrations = held_by_two_contracts();

    assert!(registrations.holds(&reg_id(REG_BILLING)));
    assert!(!registrations.holds(&reg_id("r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e99")));
    assert_eq!(
        registrations.reg_ids(),
        vec![reg_id(REG), reg_id(REG_BILLING)]
    );
}

#[test]
fn the_handler_of_an_op_is_the_one_of_the_registration_that_serves_it() {
    let registrations = held_by_two_contracts();

    assert!(registrations.handler(0, &op(CREATE)).is_some());
    assert!(registrations.handler(1, &op(ISSUE)).is_some());
    assert!(registrations.handler(0, &op(ISSUE)).is_none());
}

#[test]
fn every_registration_waits_for_its_handlers_as_long_as_its_own_drain_timeout() {
    let registrations = held_by_two_contracts();
    let asked = Instant::now();

    assert_eq!(
        registrations.drain_deadlines(asked),
        vec![
            (0, asked + Duration::from_secs(10)),
            (1, asked + Duration::from_secs(60))
        ]
    );
    assert_eq!(
        registrations.longest_drain_timeout(),
        Duration::from_secs(60)
    );
}

#[test]
fn a_registration_names_the_contract_and_group_of_the_one_the_node_refused() {
    let registrations = held_by_two_contracts();

    assert_eq!(
        registrations.refused("registration-1"),
        Some((
            "acme.billing.v1"
                .parse::<ContractPackage>()
                .expect("a package"),
            "billing-group".parse::<GroupName>().expect("a group"),
        ))
    );
    assert_eq!(registrations.refused("registration-9"), None);
}

#[test]
fn the_attempts_of_a_registration_are_the_ones_charged_to_it() {
    let mut registrations = held_by_two_contracts();
    grant_of(&mut registrations);
    registrations
        .charge(Some(&reg_id(REG)), Some(&attempt(CALL, 1)))
        .expect("orders holds credits");
    registrations
        .charge(Some(&reg_id(REG_BILLING)), Some(&attempt(CALL, 2)))
        .expect("billing holds credits");

    assert!(registrations.owned_by(&[0], &attempt(CALL, 1)));
    assert!(!registrations.owned_by(&[0], &attempt(CALL, 2)));
    assert!(registrations.owned_by(&[0, 1], &attempt(CALL, 2)));
    assert!(!registrations.owned_by(&[0, 1], &attempt(CALL, 3)));
}
