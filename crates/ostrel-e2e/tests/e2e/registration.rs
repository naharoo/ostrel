//! What a node answers a responder that asks to serve ops: every refusal of a registration, the registrations
//! of the same Session that are not touched by one, and a registration made right after a contract was pushed.

use ostrel_contract_fixtures::billing_contract::{self, Invoices};
use ostrel_contract_fixtures::example_contract::{self, Orders};
use ostrel_contract_fixtures::shipping_contract::{self, Shipments};
use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::config_options::{Authz, ClientSpec, ConfigOptions};
use ostrel_e2e::interference::Interventions;
use ostrel_e2e::node_config::{CLIENT_ID, Extra, Timing};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    GrantInvocations, Register, RejectReason as WireReason, session_client_frame,
    session_server_frame,
};

use crate::session::{Answer, billing_registration, frame, next_frame, open, refusal, register};
use crate::support::{
    BILLING_PACKAGE, LONG_CALL, Test, accepted, cluster_serving_contracts, cluster_with,
    issue_call, options,
};

const WRONG_HASH: &str = "sha256:0000000000000000000000000000000000000000000000000000000000000000";

fn refused_registrations() -> Vec<Register> {
    vec![
        Register {
            ops: vec![Shipments::DISPATCH.to_owned()],
            descriptor_set: shipping_contract::DESCRIPTOR_SET.to_vec(),
            descriptor_hash: shipping_contract::CONTENT_HASH.to_owned(),
            ..billing_registration("unknown-contract", "raw")
        },
        Register {
            descriptor_hash: WRONG_HASH.to_owned(),
            ..billing_registration("hash-mismatch", "raw")
        },
        Register {
            descriptor_set: example_contract::DESCRIPTOR_SET.to_vec(),
            descriptor_hash: example_contract::CONTENT_HASH.to_owned(),
            ..billing_registration("other-descriptor", "raw")
        },
        Register {
            ops: vec!["acme.billing.v1.Invoices/Void".to_owned()],
            ..billing_registration("op-not-in-contract", "raw")
        },
        Register {
            ops: Vec::new(),
            ..billing_registration("no-ops", "raw")
        },
        Register {
            ops: vec!["not an op".to_owned()],
            ..billing_registration("op-not-an-op-id", "raw")
        },
        Register {
            ops: vec![Invoices::ISSUE.to_owned(), Orders::MOVE.to_owned()],
            ..billing_registration("two-contracts", "raw")
        },
        billing_registration("group-not-a-group-name", "Not A Group!"),
        Register {
            capacity: 0,
            ..billing_registration("zero-capacity", "raw")
        },
        Register {
            capacity: 100_000,
            ..billing_registration("capacity-over-the-cap", "raw")
        },
        Register {
            descriptor_set: Vec::new(),
            ..billing_registration("no-descriptor", "raw")
        },
        Register {
            reg_id: "not-a-reg-id".to_owned(),
            ..billing_registration("reg-id-malformed", "raw")
        },
    ]
}

fn expected_refusals() -> Vec<(String, WireReason, Vec<String>)> {
    let hash_mismatch = format!(
        "the responder's descriptor set hashes to {}, not to the {WRONG_HASH} it declares",
        billing_contract::CONTENT_HASH
    );
    let expected = [
        (
            "unknown-contract",
            WireReason::NotFound,
            "this node serves no revision of acme.shipping.v1",
        ),
        (
            "hash-mismatch",
            WireReason::IncompatibleContract,
            hash_mismatch.as_str(),
        ),
        (
            "other-descriptor",
            WireReason::IncompatibleContract,
            "op acme.billing.v1.Invoices/Issue is not in the responder's contract",
        ),
        (
            "op-not-in-contract",
            WireReason::IncompatibleContract,
            "acme.billing.v1.Invoices/Void is not in the latest revision",
        ),
        (
            "no-ops",
            WireReason::InvalidArgument,
            "a registration serves at least one op",
        ),
        (
            "op-not-an-op-id",
            WireReason::InvalidArgument,
            "op \"not an op\" is not an op id: OpId must separate the service from the method with `/`",
        ),
        (
            "two-contracts",
            WireReason::InvalidArgument,
            "the ops of one registration belong to one contract, not to both acme.billing.v1 and acme.orders.v1",
        ),
        (
            "group-not-a-group-name",
            WireReason::InvalidArgument,
            "group \"Not A Group!\" is not a group name: group name must start with a lowercase ASCII letter or digit, found 'N'",
        ),
        (
            "zero-capacity",
            WireReason::InvalidArgument,
            "a registration that can hold no invocation serves nothing",
        ),
        (
            "capacity-over-the-cap",
            WireReason::InvalidArgument,
            "a capacity of 100000 is over caps.max_capacity_per_session, which is 1024",
        ),
        (
            "no-descriptor",
            WireReason::IncompatibleContract,
            "the responder's descriptor set has no canonical form: descriptor set contains no files",
        ),
        (
            "reg-id-malformed",
            WireReason::InvalidArgument,
            "reg_id \"not-a-reg-id\" is not a registration id: identifier must start with `r_`",
        ),
    ];
    expected
        .into_iter()
        .map(|(reg_ref, reason, violation)| {
            (reg_ref.to_owned(), reason, vec![violation.to_owned()])
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn every_registration_a_node_refuses_is_answered_with_its_reference_its_reason_and_its_violations_and_the_session_serves_on()
-> Test {
    let cluster = cluster_serving_contracts(2).await?;
    let caller = cluster.client(1).await?;
    let raw = cluster.raw_client(0).await?;
    let mut session = open(&raw).await?;
    let Answer::Registered(good) =
        register(&mut session, billing_registration("good", "raw")).await?
    else {
        return Err("the first registration was refused".into());
    };

    let mut refusals = Vec::new();
    for registration in refused_registrations() {
        refusals.push(refusal(register(&mut session, registration).await?)?);
    }

    assert_eq!(refusals, expected_refusals());
    session
        .send(frame(session_client_frame::Frame::Grant(
            GrantInvocations {
                reg_id: good.reg_id.clone(),
                n: 1,
            },
        )))
        .await?;
    let handle = accepted(&caller, issue_call("after-refusals", LONG_CALL)?).await?;
    let served = next_frame(&mut session).await?;
    assert!(
        matches!(served, session_server_frame::Frame::Invocation(_)),
        "the registration that was accepted is given the call: {served:?}"
    );
    drop(handle);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_registration_of_an_op_the_serve_rule_does_not_let_the_client_serve_is_refused_permission_denied_without_the_rule()
-> Test {
    const SERVING_CLIENT: &str = "e2e-serving";
    let cluster = cluster_with(ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                clients: vec![
                    ConfigOptions::default().clients.remove(0),
                    ClientSpec::with_secret(SERVING_CLIENT, "serving-secret")?,
                ],
                authz: Authz {
                    serve: Authz::clients_only(&[SERVING_CLIENT]),
                    ..Authz::default()
                },
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(2)
    })
    .await?;
    let mut denied = open(&cluster.raw_client_as(0, CLIENT_ID).await?).await?;
    let mut allowed = open(&cluster.raw_client_as(1, SERVING_CLIENT).await?).await?;

    let refused = refusal(register(&mut denied, billing_registration("denied", "raw")).await?)?;
    let accepted = register(&mut allowed, billing_registration("allowed", "raw")).await?;

    assert_eq!(
        refused,
        (
            "denied".to_owned(),
            WireReason::PermissionDenied,
            vec!["acme.billing.v1.Invoices/Issue: permission denied".to_owned()]
        )
    );
    assert!(matches!(accepted, Answer::Registered(_)));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_registration_right_after_a_contract_was_pushed_to_one_node_is_accepted_by_every_node()
-> Test {
    let cluster = ostrel_e2e::cluster::Cluster::start(ClusterOptions {
        timing: Timing {
            contracts_poll_interval: std::time::Duration::from_hours(1),
            ..Timing::default()
        },
        ..options(3)
    })
    .await?;
    let pushed = cluster
        .push(0, BILLING_PACKAGE, billing_contract::DESCRIPTOR_SET)
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);

    let mut answers = Vec::new();
    for node in 0..3 {
        let mut session = open(&cluster.raw_client(node).await?).await?;
        answers.push(register(&mut session, billing_registration("fresh", "raw")).await?);
    }

    for answer in answers {
        assert!(
            matches!(answer, Answer::Registered(_)),
            "a node refused a registration of the revision that was just pushed: {:?}",
            refusal(answer)
        );
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_registration_right_after_a_push_is_accepted_by_the_node_that_took_it_when_no_notification_and_no_poll_reaches_it()
-> Test {
    let cluster = ostrel_e2e::cluster::Cluster::start(ClusterOptions {
        timing: Timing {
            contracts_poll_interval: std::time::Duration::from_hours(1),
            ..Timing::default()
        },
        extra: Extra {
            interference: true,
            ..Extra::default()
        },
        ..options(1)
    })
    .await?;
    let interventions = Interventions::in_dir(cluster.dir().to_path_buf());
    let launch = cluster.nodes[0].launch_token().to_owned();
    interventions.drop_notifications(&launch, "ContractsChanged")?;

    let pushed = cluster
        .push(0, BILLING_PACKAGE, billing_contract::DESCRIPTOR_SET)
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    interventions
        .until_acknowledged(&launch, "dropped ContractsChanged")
        .await?;
    let mut session = open(&cluster.raw_client(0).await?).await?;
    let answer = register(&mut session, billing_registration("fresh", "raw")).await?;

    assert!(
        matches!(answer, Answer::Registered(_)),
        "the node that took the push refused a registration of the revision it wrote: {:?}",
        refusal(answer)
    );
    Ok(())
}
