use std::time::SystemTime;

use ostrel_auth::authz::{Denial, ServeRule};
use ostrel_auth::cel::ClientIdentity;
use ostrel_config::CelExpression;
use ostrel_config::{CapsConfig, RespondersConfig};
use ostrel_proto::ostrel::gateway::v1::RejectReason;
use ostrel_registry::breaking_changes::{BreakingRule, ResponderViolation};

use super::*;
use crate::capabilities::StreamsCapability;
use crate::responders::serve_rule::ServeDenied;
use crate::responders::settings::{Capacity, CapacityError};
use crate::supported_semantics::UnsupportedFeature;
use crate::test_backend::FakeBackend;
use crate::test_support::{
    SERVED_CONTRACT, backend_clock, cel_compiler, config, op, orders_revision, synced_revisions,
};

const CREATE: &str = "acme.orders.v1.Orders/Create";
const LOOKUP: &str = "acme.orders.v1.Orders/Lookup";
const WATCH: &str = "acme.orders.v1.Orders/Watch";
const SLOW: &str = "acme.orders.v1.Orders/Slow";
const ENCRYPTED: &str = "acme.orders.v1.Orders/Encrypted";
const PATIENT: &str = "acme.orders.v1.Orders/Patient";
const REPORTING: &str = "acme.orders.v1.Orders/Reporting";
const GUARDED: &str = "acme.orders.v1.Orders/Guarded";

/// A node holding the `SERVED_CONTRACT` revision, with the Backend it loaded it from.
struct Fixture {
    backend: FakeBackend,
    latest: Arc<LatestRevisions>,
}

async fn fixture() -> Fixture {
    fixture_of(SERVED_CONTRACT).await
}

async fn fixture_of(body: &str) -> Fixture {
    let backend = FakeBackend::new(backend_clock());
    backend.store_revision(orders_revision(body, 1));
    let latest = synced_revisions(&backend).await;
    Fixture { backend, latest }
}

fn responder(client_id: &str) -> ClientIdentity {
    ClientIdentity {
        id: client_id.to_owned(),
        labels: BTreeMap::from([("tenant".to_owned(), "acme".to_owned())]),
    }
}

/// A `Register` for `ops`, carrying the `SERVED_CONTRACT` descriptor set and its hash.
fn request(ops: &[&str]) -> RegistrationRequest {
    request_of(SERVED_CONTRACT, ops)
}

fn request_of(body: &str, ops: &[&str]) -> RegistrationRequest {
    let revision = orders_revision(body, 1);
    RegistrationRequest {
        reg_id: None,
        group: "eu".to_owned(),
        ops: ops.iter().map(|op| (*op).to_owned()).collect(),
        capacity: 4,
        descriptor_set: revision.descriptor_set.to_vec(),
        descriptor_hash: revision.meta.content_hash.to_string(),
        labels: BTreeMap::new(),
    }
}

fn caps(max_capacity_per_session: u32) -> CapsConfig {
    CapsConfig {
        max_capacity_per_session,
        ..config().caps
    }
}

fn cluster_policy() -> Arc<ClusterPolicy> {
    Arc::new(ClusterPolicy::from_config(&config()).expect("the test cluster policy is valid"))
}

fn responders(max_registrations_per_session: u32) -> RespondersConfig {
    RespondersConfig {
        max_registrations_per_session,
        ..config().responders
    }
}

/// Accepts the request against the node's rules, with room for sixteen invocations and four registrations.
fn accept(
    fixture: &Fixture,
    request: &RegistrationRequest,
    client: &ClientIdentity,
    held: &SessionRegistrations,
) -> Result<AcceptedRegistration, RegisterRefused> {
    accept_with(fixture, request, client, held, &caps(16), &responders(4))
}

fn accept_with(
    fixture: &Fixture,
    request: &RegistrationRequest,
    client: &ClientIdentity,
    held: &SessionRegistrations,
    caps: &CapsConfig,
    responders: &RespondersConfig,
) -> Result<AcceptedRegistration, RegisterRefused> {
    let cel = cel_compiler();
    let policy = cluster_policy();
    accept_registration(
        request,
        client,
        held,
        &RegistrationRules {
            latest: &fixture.latest,
            policy,
            cel: &cel,
            authz_defaults: &crate::test_support::authz_defaults(),
            responders,
            caps,
        },
        SystemTime::UNIX_EPOCH,
    )
}

#[tokio::test]
async fn a_registration_for_a_subset_of_a_services_ops_is_accepted() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();

    let accepted = accept(
        &fixture,
        &request(&[CREATE]),
        &responder("orders-app"),
        &held,
    )
    .expect("a responder may serve one op of a service");

    assert_eq!(accepted.ops, vec![op(CREATE)]);
    assert_eq!(accepted.capacity, Capacity::new(4, &caps(16)).unwrap());
    assert_eq!(accepted.group, "eu".parse().unwrap());
}

#[tokio::test]
async fn a_registration_without_a_reg_id_is_given_a_new_one() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();

    let first = accept(
        &fixture,
        &request(&[CREATE]),
        &responder("orders-app"),
        &held,
    )
    .expect("the registration is accepted");
    let second = accept(
        &fixture,
        &request(&[CREATE]),
        &responder("orders-app"),
        &held,
    )
    .expect("the registration is accepted");

    assert_ne!(first.reg_id, second.reg_id);
}

#[tokio::test]
async fn a_resume_keeps_the_reg_id_the_responder_names() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();
    let reg_id = RegId::generate();
    let resumed = RegistrationRequest {
        reg_id: Some(reg_id.to_string()),
        ..request(&[CREATE])
    };

    let accepted = accept(&fixture, &resumed, &responder("orders-app"), &held)
        .expect("the registration is accepted");

    assert_eq!(accepted.reg_id, reg_id);
}

#[tokio::test]
async fn a_reg_id_that_is_not_a_reg_id_is_refused() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();
    let named = "r_not-a-uuid";
    let resumed = RegistrationRequest {
        reg_id: Some(named.to_owned()),
        ..request(&[CREATE])
    };

    let refused = accept(&fixture, &resumed, &responder("orders-app"), &held)
        .expect_err("it is not a reg id");

    assert_eq!(
        refused,
        RegisterRefused::RegIdNotARegId {
            named: named.to_owned(),
            error: named.parse::<RegId>().expect_err("it is not a reg id"),
        }
    );
    assert_eq!(refused.reason(), RejectReason::InvalidArgument);
}

#[tokio::test]
async fn a_group_that_is_not_a_group_name_is_refused() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();
    let named = "EU";
    let request = RegistrationRequest {
        group: named.to_owned(),
        ..request(&[CREATE])
    };

    let refused = accept(&fixture, &request, &responder("orders-app"), &held)
        .expect_err("an uppercase group name is not one");

    assert_eq!(
        refused,
        RegisterRefused::GroupNotAGroupName {
            named: named.to_owned(),
            error: GroupName::try_from(named).expect_err("it is not a group name"),
        }
    );
    assert_eq!(refused.reason(), RejectReason::InvalidArgument);
}

#[tokio::test]
async fn a_registration_serving_no_op_is_refused() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();

    let refused = accept(&fixture, &request(&[]), &responder("orders-app"), &held)
        .expect_err("a registration serves at least one op");

    assert_eq!(refused, RegisterRefused::NoOps);
    assert_eq!(refused.reason(), RejectReason::InvalidArgument);
}

#[tokio::test]
async fn an_op_that_is_not_an_op_id_is_refused() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();
    let named = "Orders/Create";

    let refused = accept(
        &fixture,
        &request(&[named]),
        &responder("orders-app"),
        &held,
    )
    .expect_err("an op without a package is not an op id");

    assert_eq!(
        refused,
        RegisterRefused::OpNotAnOpId {
            named: named.to_owned(),
            error: named.parse::<OpId>().expect_err("it is not an op id"),
        }
    );
    assert_eq!(refused.reason(), RejectReason::InvalidArgument);
}

#[tokio::test]
async fn a_registration_spanning_two_contracts_is_refused() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();
    let elsewhere = "acme.billing.v1.Invoices/Create";

    let refused = accept(
        &fixture,
        &request(&[CREATE, elsewhere]),
        &responder("orders-app"),
        &held,
    )
    .expect_err("the descriptor set is one contract's");

    assert_eq!(
        refused,
        RegisterRefused::TwoContracts {
            first: "acme.orders.v1".parse().unwrap(),
            second: "acme.billing.v1".parse().unwrap(),
        }
    );
    assert_eq!(refused.reason(), RejectReason::InvalidArgument);
}

#[tokio::test]
async fn a_capacity_the_cap_refuses_refuses_the_registration() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();
    let over = RegistrationRequest {
        capacity: 17,
        ..request(&[CREATE])
    };
    let zero = RegistrationRequest {
        capacity: 0,
        ..request(&[CREATE])
    };

    let refused = accept(&fixture, &over, &responder("orders-app"), &held)
        .expect_err("the capacity is over the cap");

    assert_eq!(
        refused,
        RegisterRefused::Capacity(CapacityError::OverCap {
            capacity: 17,
            max: 16
        })
    );
    assert_eq!(refused.reason(), RejectReason::InvalidArgument);
    assert_eq!(
        accept(&fixture, &zero, &responder("orders-app"), &held),
        Err(RegisterRefused::Capacity(CapacityError::Zero))
    );
    let at_cap = RegistrationRequest {
        capacity: 16,
        ..request(&[CREATE])
    };
    assert!(
        accept(&fixture, &at_cap, &responder("orders-app"), &held).is_ok(),
        "the cap itself is accepted"
    );
}

#[tokio::test]
async fn one_registration_over_the_sessions_limit_is_refused() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    let caps = caps(16);
    let only_two = responders(2);
    held.hold(RegId::generate(), Capacity::new(1, &caps).unwrap());

    let at_limit = accept_with(
        &fixture,
        &request(&[CREATE]),
        &responder("orders-app"),
        &held,
        &caps,
        &only_two,
    );
    held.hold(RegId::generate(), Capacity::new(1, &caps).unwrap());
    let over_limit = accept_with(
        &fixture,
        &request(&[CREATE]),
        &responder("orders-app"),
        &held,
        &caps,
        &only_two,
    );

    assert!(at_limit.is_ok(), "{at_limit:?}");
    assert_eq!(
        over_limit,
        Err(RegisterRefused::TooManyRegistrations { held: 2, max: 2 })
    );
    assert_eq!(
        over_limit.unwrap_err().reason(),
        RejectReason::InvalidArgument
    );
}

#[tokio::test]
async fn a_registration_the_session_already_holds_is_accepted_at_the_limit() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    let caps = caps(16);
    let reg_id = RegId::generate();
    held.hold(reg_id, Capacity::new(1, &caps).unwrap());
    let resumed = RegistrationRequest {
        reg_id: Some(reg_id.to_string()),
        ..request(&[CREATE])
    };

    let accepted = accept_with(
        &fixture,
        &resumed,
        &responder("orders-app"),
        &held,
        &caps,
        &responders(1),
    );

    assert!(
        accepted.is_ok(),
        "re-registering takes no further room: {accepted:?}"
    );
}

#[tokio::test]
async fn a_contract_the_node_does_not_hold_is_refused_as_unknown() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();
    let elsewhere = "acme.billing.v1.Invoices/Create";

    let refused = accept(
        &fixture,
        &request(&[elsewhere]),
        &responder("orders-app"),
        &held,
    )
    .expect_err("the node holds no revision of that contract");

    assert_eq!(
        refused,
        RegisterRefused::UnknownContract {
            package: "acme.billing.v1".parse().unwrap()
        }
    );
    assert_eq!(refused.reason(), RejectReason::NotFound);
}

#[tokio::test]
async fn an_op_the_latest_revision_does_not_have_is_refused_as_incompatible() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();
    let missing = "acme.orders.v1.Orders/Vanished";

    let refused = accept(
        &fixture,
        &request(&[missing]),
        &responder("orders-app"),
        &held,
    )
    .expect_err("the latest revision has no such op");

    assert_eq!(refused, RegisterRefused::OpNotInLatest { op: op(missing) });
    assert_eq!(refused.reason(), RejectReason::IncompatibleContract);
}

#[tokio::test]
async fn an_op_that_waits_for_a_responder_is_served() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();

    let accepted = accept(
        &fixture,
        &request(&[PATIENT]),
        &responder("orders-app"),
        &held,
    )
    .expect("an op that waits for a responder is served");

    assert_eq!(accepted.ops, vec![op(PATIENT)]);
}

#[tokio::test]
async fn an_invalid_op_is_refused_as_policy_invalid() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();

    let refused = accept(
        &fixture,
        &request(&[CREATE, SLOW]),
        &responder("orders-app"),
        &held,
    )
    .expect_err("Slow exceeds the timeout cap");

    assert_eq!(refused, RegisterRefused::OpInvalid { op: op(SLOW) });
    assert_eq!(refused.reason(), RejectReason::PolicyInvalid);
}

#[tokio::test]
async fn an_op_that_encrypts_its_payloads_is_refused_by_name_as_not_supported_yet() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();

    let refused = accept(
        &fixture,
        &request(&[ENCRYPTED]),
        &responder("orders-app"),
        &held,
    )
    .expect_err("payload encryption is not served yet");

    assert_eq!(
        refused,
        RegisterRefused::NotYetSupported {
            op: op(ENCRYPTED),
            feature: UnsupportedFeature::PayloadEncryption,
        }
    );
    assert_eq!(refused.reason(), RejectReason::Unsupported);
}

#[tokio::test]
async fn a_server_stream_op_is_served_to_a_responder_that_lists_streams() {
    let fixture = fixture().await;
    let held = SessionRegistrations::listing(StreamsCapability::Listed);

    let accepted = accept(
        &fixture,
        &request(&[WATCH]),
        &responder("orders-app"),
        &held,
    )
    .expect("a responder that lists streams serves a server-stream op");

    assert_eq!(accepted.ops, vec![op(WATCH)]);
}

#[tokio::test]
async fn an_op_that_asks_for_progress_is_served() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();

    let accepted = accept(
        &fixture,
        &request(&[REPORTING]),
        &responder("orders-app"),
        &held,
    )
    .expect("an op that asks its handlers for progress is served");

    assert_eq!(accepted.ops, vec![op(REPORTING)]);
}

#[tokio::test]
async fn an_op_the_responder_may_not_serve_refuses_the_whole_registration() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();

    let refused = accept(
        &fixture,
        &request(&[CREATE, GUARDED]),
        &responder("orders-app"),
        &held,
    )
    .expect_err("only billing-app may serve Guarded");

    assert_eq!(
        refused,
        RegisterRefused::ServeDenied {
            op: op(GUARDED),
            denial: Box::new(ServeDenied::Denied(Denial::RuleNotSatisfied)),
        }
    );
    assert_eq!(refused.reason(), RejectReason::PermissionDenied);
    assert_eq!(
        refused.violations(),
        vec![format!("{GUARDED}: permission denied")],
        "the detail never says which rule failed"
    );
}

#[test]
fn a_reg_id_another_client_holds_is_refused_as_a_permission_denied_that_says_why() {
    let reg_id = RegId::generate();

    let refused = RegisterRefused::RegIdTaken { reg_id };

    assert_eq!(refused.reason(), RejectReason::PermissionDenied);
    assert_eq!(
        refused.violations(),
        vec![format!(
            "registration {reg_id} is live and belongs to another client or defines another group or other ops, and only its owner re-binds it as it was defined"
        )]
    );
}

#[tokio::test]
async fn a_responder_the_cluster_default_denies_may_serve_nothing() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();

    let refused = accept(
        &fixture,
        &request(&[CREATE]),
        &responder("billing-app"),
        &held,
    )
    .expect_err("the cluster default allows only orders-app");

    assert_eq!(
        refused,
        RegisterRefused::ServeDenied {
            op: op(CREATE),
            denial: Box::new(ServeDenied::Denied(Denial::RuleNotSatisfied)),
        }
    );
}

#[tokio::test]
async fn the_responder_whose_own_rule_allows_it_serves_the_guarded_op() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();

    let accepted = accept(
        &fixture,
        &request(&[GUARDED]),
        &responder("billing-app"),
        &held,
    );

    assert!(accepted.is_ok(), "{accepted:?}");
}

#[tokio::test]
async fn a_descriptor_set_that_is_not_the_contract_it_declares_is_refused() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();
    let request = RegistrationRequest {
        descriptor_hash: "sha256:0000000000000000000000000000000000000000000000000000000000000000"
            .to_owned(),
        ..request(&[CREATE])
    };

    let refused = accept(&fixture, &request, &responder("orders-app"), &held)
        .expect_err("the set hashes to another content hash");

    assert!(
        matches!(
            refused,
            RegisterRefused::Contract(ResponderContractError::HashMismatch { .. })
        ),
        "{refused:?}"
    );
    assert_eq!(refused.reason(), RejectReason::IncompatibleContract);
}

/// The served contract with `Order.id` turned into bytes, which is breaking in both directions.
const BROKEN_CONTRACT: &str = r#"
message CreateOrder { string sku = 1; uint32 quantity = 2; }
message Order { bytes id = 1; }
message OutOfStock { string sku = 1; }
service Orders {
  rpc Create(CreateOrder) returns (Order) { option (ostrel.op) = { errors: ["acme.orders.v1.OutOfStock"] }; }
  rpc Lookup(CreateOrder) returns (Order);
}
"#;

/// The served contract with one more field and one more op, which is additive in one direction.
const NEWER_CONTRACT: &str = r#"
message CreateOrder { string sku = 1; uint32 quantity = 2; string note = 3; }
message Order { string id = 1; }
message OutOfStock { string sku = 1; }
service Orders {
  rpc Create(CreateOrder) returns (Order) { option (ostrel.op) = { errors: ["acme.orders.v1.OutOfStock"] }; }
  rpc Lookup(CreateOrder) returns (Order);
  rpc Added(CreateOrder) returns (Order);
}
"#;

#[tokio::test]
async fn a_contract_incompatible_in_both_directions_is_refused_with_its_violations() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();

    let refused = accept(
        &fixture,
        &request_of(BROKEN_CONTRACT, &[CREATE]),
        &responder("orders-app"),
        &held,
    )
    .expect_err("Order.id changed type");

    let RegisterRefused::Incompatible(incompatible) = &refused else {
        panic!("an incompatible contract is refused as one, not {refused:?}");
    };
    assert!(
        incompatible.violations().iter().any(|violation| matches!(
            violation,
            ResponderViolation::BreakingAsOlder(change)
                if change.rule() == BreakingRule::FieldTypeChanged
        )),
        "{:?}",
        incompatible.violations()
    );
    assert_eq!(refused.reason(), RejectReason::IncompatibleContract);
    assert_ne!(refused.violations(), Vec::<String>::new());
}

#[tokio::test]
async fn a_responder_on_a_newer_additive_revision_is_accepted() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();

    let accepted = accept(
        &fixture,
        &request_of(NEWER_CONTRACT, &[CREATE, LOOKUP]),
        &responder("orders-app"),
        &held,
    );

    assert!(accepted.is_ok(), "{accepted:?}");
}

#[tokio::test]
async fn a_responder_on_an_older_revision_is_accepted() {
    let fixture = fixture_of(NEWER_CONTRACT).await;
    let held = SessionRegistrations::default();

    let accepted = accept(
        &fixture,
        &request_of(SERVED_CONTRACT, &[CREATE, LOOKUP]),
        &responder("orders-app"),
        &held,
    );

    assert!(accepted.is_ok(), "{accepted:?}");
}

#[tokio::test]
async fn an_op_the_responders_own_contract_lacks_is_refused_as_incompatible() {
    let fixture = fixture_of(NEWER_CONTRACT).await;
    let held = SessionRegistrations::default();

    let refused = accept(
        &fixture,
        &request_of(SERVED_CONTRACT, &[CREATE, "acme.orders.v1.Orders/Added"]),
        &responder("orders-app"),
        &held,
    )
    .expect_err("the responder's contract has no Added");

    let RegisterRefused::Incompatible(incompatible) = &refused else {
        panic!("an incompatible contract is refused as one, not {refused:?}");
    };
    assert_eq!(
        incompatible.violations(),
        [ResponderViolation::OpNotInResponder(op(
            "acme.orders.v1.Orders/Added"
        ))]
    );
}

#[tokio::test]
async fn the_node_keeps_nothing_in_the_backend_while_it_checks_a_registration() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();
    fixture.backend.take_calls();

    accept(
        &fixture,
        &request(&[CREATE]),
        &responder("orders-app"),
        &held,
    )
    .expect("the registration is accepted");

    assert_eq!(fixture.backend.take_calls(), Vec::new());
}

#[tokio::test]
async fn an_op_whose_serve_rule_no_longer_compiles_is_served_by_nobody() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();
    let unservable = "acme.orders.v1.Orders/Unservable";

    let refused = accept(
        &fixture,
        &request(&[unservable]),
        &responder("orders-app"),
        &held,
    )
    .expect_err("the op's serve rule names no known function");

    let RegisterRefused::ServeDenied { op: named, denial } = &refused else {
        panic!("an op nobody may serve is refused as one, not {refused:?}");
    };
    assert_eq!(named, &op(unservable));
    assert!(
        matches!(denial.as_ref(), ServeDenied::Uncompilable(_)),
        "{denial:?}"
    );
    assert_eq!(refused.reason(), RejectReason::PermissionDenied);
    assert_eq!(
        refused.violations(),
        vec![format!(
            "{unservable}: the op's authz.serve does not compile under the current configuration: {}",
            ServeRule::compile_contract(&cel_compiler(), &CelExpression::new("serves(group)"))
                .expect_err("the expression names no known function")
        )],
        "an uncompilable rule is Ostrel's own problem, so the responder is told what it is"
    );
}

#[tokio::test]
async fn a_latest_revision_whose_ops_no_longer_read_refuses_every_registration() {
    let fixture = fixture_of(crate::test_support::ORDERS_CONTRACT).await;
    let held = SessionRegistrations::default();

    let refused = accept(
        &fixture,
        &request(&[CREATE]),
        &responder("orders-app"),
        &held,
    )
    .expect_err("the latest revision has an op whose options do not read");

    assert!(
        matches!(refused, RegisterRefused::LatestUnreadable(_)),
        "{refused:?}"
    );
    assert_eq!(refused.reason(), RejectReason::PolicyInvalid);
    assert_ne!(refused.violations(), Vec::<String>::new());
}

#[tokio::test]
async fn every_refusal_tells_the_responder_what_it_broke() {
    let fixture = fixture().await;
    let held = SessionRegistrations::default();
    let refusals = [
        RegisterRefused::RegIdNotARegId {
            named: "r_x".to_owned(),
            error: "r_x".parse::<RegId>().expect_err("it is not a reg id"),
        },
        RegisterRefused::GroupNotAGroupName {
            named: "EU".to_owned(),
            error: GroupName::try_from("EU").expect_err("it is not a group name"),
        },
        RegisterRefused::NoOps,
        RegisterRefused::OpNotAnOpId {
            named: "Orders/Create".to_owned(),
            error: "Orders/Create"
                .parse::<OpId>()
                .expect_err("it is not an op id"),
        },
        RegisterRefused::TwoContracts {
            first: "acme.orders.v1".parse().unwrap(),
            second: "acme.billing.v1".parse().unwrap(),
        },
        RegisterRefused::Capacity(CapacityError::Zero),
        RegisterRefused::TooManyRegistrations { held: 4, max: 4 },
        RegisterRefused::UnknownContract {
            package: "acme.billing.v1".parse().unwrap(),
        },
        RegisterRefused::OpNotInLatest { op: op(CREATE) },
        RegisterRefused::OpInvalid { op: op(SLOW) },
        RegisterRefused::NotYetSupported {
            op: op(WATCH),
            feature: UnsupportedFeature::PayloadEncryption,
        },
        RegisterRefused::ServeDenied {
            op: op(GUARDED),
            denial: Box::new(ServeDenied::Denied(Denial::RuleNotSatisfied)),
        },
    ];

    let told: Vec<String> = refusals
        .iter()
        .map(|refused| refused.violations().join("; "))
        .collect();

    assert_eq!(
        told,
        vec![
            "reg_id \"r_x\" is not a registration id: identifier must continue with a lowercase, hyphenated UUID".to_owned(),
            "group \"EU\" is not a group name: group name must start with a lowercase ASCII letter or digit, found 'E'".to_owned(),
            "a registration serves at least one op".to_owned(),
            "op \"Orders/Create\" is not an op id: OpId has no package before the service".to_owned(),
            "the ops of one registration belong to one contract, not to both acme.orders.v1 and acme.billing.v1".to_owned(),
            "a registration that can hold no invocation serves nothing".to_owned(),
            "the Session holds 4 registrations, and responders.max_registrations_per_session allows 4".to_owned(),
            "this node serves no revision of acme.billing.v1".to_owned(),
            format!("{CREATE} is not in the latest revision"),
            format!("{SLOW} is invalid under the current configuration"),
            format!("{WATCH}: payload encryption is not supported yet"),
            format!("{GUARDED}: permission denied"),
        ]
    );
    let contract =
        accept(
            &fixture,
            &RegistrationRequest {
                descriptor_hash:
                    "sha256:0000000000000000000000000000000000000000000000000000000000000000"
                        .to_owned(),
                ..request(&[CREATE])
            },
            &responder("orders-app"),
            &held,
        )
        .expect_err("the set hashes to another content hash");
    assert_ne!(contract.violations(), Vec::<String>::new());
}

const STREAMING_CONTRACT: &str = r"
message Req { string id = 1; }
message Res { string id = 1; }
service Streams {
  rpc Watch(Req) returns (stream Res);
  rpc Upload(stream Req) returns (Res);
  rpc Chat(stream Req) returns (stream Res);
  rpc Create(Req) returns (Res);
}
";

const STREAMING_OPS: [(&str, &str); 3] = [
    ("acme.orders.v1.Streams/Watch", "REQUEST_STREAM"),
    ("acme.orders.v1.Streams/Upload", "STREAM_REQUEST"),
    ("acme.orders.v1.Streams/Chat", "CHANNEL"),
];

const STREAMS_CREATE: &str = "acme.orders.v1.Streams/Create";

fn refused_with(
    fixture: &Fixture,
    ops: &[&str],
    streams: StreamsCapability,
) -> Result<AcceptedRegistration, RegisterRefused> {
    accept(
        fixture,
        &request_of(STREAMING_CONTRACT, ops),
        &responder("orders-app"),
        &SessionRegistrations::listing(streams),
    )
}

#[tokio::test]
async fn a_responder_that_does_not_list_streams_is_refused_every_streaming_exchange_pattern() {
    let fixture = fixture_of(STREAMING_CONTRACT).await;

    for (name, pattern) in STREAMING_OPS {
        let refused = refused_with(&fixture, &[name], StreamsCapability::NotListed)
            .expect_err("the responder lists no streams");

        assert_eq!(refused.reason(), RejectReason::Unsupported, "op {name}");
        assert_eq!(
            refused.violations(),
            [format!(
                "{name}: the {pattern} exchange pattern needs the responder to list the streams capability"
            )],
            "op {name}"
        );
    }
}

#[tokio::test]
async fn a_responder_that_lists_streams_is_registered_every_streaming_exchange_pattern() {
    let fixture = fixture_of(STREAMING_CONTRACT).await;

    for (name, _pattern) in STREAMING_OPS {
        let accepted = refused_with(&fixture, &[name], StreamsCapability::Listed)
            .unwrap_or_else(|refused| panic!("op {name}: {refused:?}"));

        assert_eq!(accepted.ops, vec![op(name)], "op {name}");
    }
}

#[tokio::test]
async fn a_registration_of_a_unary_op_and_a_streaming_one_is_refused_whole_by_the_streaming_one() {
    let fixture = fixture_of(STREAMING_CONTRACT).await;

    let refused = refused_with(
        &fixture,
        &[STREAMS_CREATE, STREAMING_OPS[0].0],
        StreamsCapability::NotListed,
    )
    .expect_err("one op needs a capability the responder does not list");

    assert_eq!(
        refused.violations(),
        [format!(
            "{}: the REQUEST_STREAM exchange pattern needs the responder to list the streams capability",
            STREAMING_OPS[0].0
        )]
    );
}

#[tokio::test]
async fn a_unary_op_is_registered_whatever_the_responder_lists() {
    let fixture = fixture_of(STREAMING_CONTRACT).await;

    for streams in [StreamsCapability::NotListed, StreamsCapability::Listed] {
        let accepted = refused_with(&fixture, &[STREAMS_CREATE], streams)
            .expect("a unary op needs no capability");

        assert_eq!(accepted.ops, vec![op(STREAMS_CREATE)], "{streams:?}");
    }
}
