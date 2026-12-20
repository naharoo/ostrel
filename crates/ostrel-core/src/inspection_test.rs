use bytes::Bytes;
use ostrel_backend::types::{AppErrorBlob, AttemptResult, ForwardedToken, Next};
use ostrel_crypto::Purpose;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{AppError, ExchangePattern, Outcome, OutcomeCode};
use prost::Message as _;
use prost_reflect::{DescriptorPool, DynamicMessage, Value};
use serde_json::json;

use super::*;
use crate::payload_seal::Place;
use crate::sealed_result::{ResultHome, seal_result};
use crate::test_seal::{SealRig, reading_rig, seal_rig};
use crate::test_support::{
    BroadcastFixture, CREATE, CallFixture, CallSettings, ORDERS_CONTRACT, create_order_payload,
    orders_revision,
};

const USER_TOKEN: &[u8] = b"user-token-marker-5f3a";

fn contract_with_a_declared_error() -> String {
    ORDERS_CONTRACT
        .replace(
            "rpc Create(CreateOrder) returns (Order);",
            "rpc Create(CreateOrder) returns (Order) { option (ostrel.op) = { errors: [\"acme.orders.v1.OutOfStock\"] }; }",
        )
        .replace(
            "message Order {",
            "message OutOfStock { string sku = 1; }\nmessage Order {",
        )
}

fn message(name: &str, fields: &[(&str, &str)]) -> Vec<u8> {
    let revision = orders_revision(&contract_with_a_declared_error(), 1);
    let pool = DescriptorPool::decode(revision.descriptor_set.as_ref()).expect("a descriptor set");
    let descriptor = pool
        .get_message_by_name(&format!("acme.orders.v1.{name}"))
        .expect("the message is declared");
    let mut message = DynamicMessage::new(descriptor);
    for (field, value) in fields {
        message.set_field_by_name(field, Value::String((*value).to_owned()));
    }
    message.encode_to_vec()
}

fn order(id: &str) -> Vec<u8> {
    message("Order", &[("id", id)])
}

fn out_of_stock(sku: &str) -> AppError {
    AppError {
        r#type: "acme.orders.v1.OutOfStock".to_owned(),
        payload: message("OutOfStock", &[("sku", sku)]),
        retryable: false,
        message: "no stock".to_owned(),
    }
}

/// How the call under test is admitted.
#[derive(Clone, Copy)]
struct Setup {
    inspectable: bool,
    encrypted: bool,
    pattern: ExchangePattern,
    revision: u32,
}

const INSPECTABLE: Setup = Setup {
    inspectable: true,
    encrypted: true,
    pattern: ExchangePattern::RequestResponse,
    revision: 1,
};

struct Rig {
    fixture: CallFixture,
    /// The node that admitted the call, which sealed what the Backend holds.
    writer: SealRig,
    /// The node that inspects: it holds no plaintext key, so every payload it opens asks its provider.
    reader: SealRig,
    id: CallId,
}

impl Rig {
    async fn running(setup: Setup) -> Self {
        let writer = seal_rig();
        let id = CallId::generate();
        let request = if setup.encrypted {
            writer
                .seal
                .seal(
                    true,
                    &Place {
                        call_id: &id.to_string(),
                        op_id: CREATE,
                        tenant: "",
                        purpose: Purpose::Request,
                        seq: 0,
                    },
                    Bytes::from(create_order_payload(3)),
                )
                .await
                .expect("the request is sealed")
                .to_vec()
        } else {
            create_order_payload(3)
        };
        let fixture = CallFixture::running_admitting(
            &contract_with_a_declared_error(),
            CallSettings::default(),
            setup.pattern,
            |call| {
                call.call_id = id;
                call.record.call_id = id.to_string();
                call.record.revision = setup.revision;
                call.forwarded_token = Some(ForwardedToken::new(Bytes::from_static(USER_TOKEN)));
                if !matches!(
                    setup.pattern,
                    ExchangePattern::StreamRequest | ExchangePattern::Channel
                ) {
                    call.record.request = request;
                }
                let policy = call.record.policy.as_mut().expect("the call has a policy");
                policy.inspectable = setup.inspectable;
                policy.encrypt_payloads = setup.encrypted;
                policy.forward_token = true;
            },
        )
        .await;
        let reader = reading_rig(&writer);
        Self {
            fixture,
            writer,
            reader,
            id,
        }
    }

    fn inspection(&self) -> Inspection<'_> {
        Inspection::new(
            &self.fixture.backend,
            &self.fixture.latest,
            &self.reader.seal,
        )
    }

    async fn inspect(&self, part: PayloadPart) -> Result<Inspected, InspectionRefused> {
        self.inspection()
            .inspect(self.id, part, Clearance::Admin)
            .await
    }

    /// The attempt ends with `result`, enveloped as the node that ran it would have.
    async fn end_with(&self, result: AttemptResult) {
        let record = self.fixture.record().await;
        let sealed = seal_result(
            &self.writer.seal,
            &ResultHome::of_record(&record),
            &self.id.to_string(),
            result,
        )
        .await
        .expect("the result is sealed");
        self.fixture
            .backend
            .complete(&self.fixture.attempt, sealed, Next::Final)
            .await
            .expect("the attempt completes");
    }

    async fn end_ok(&self, id: &str) {
        self.end_with(AttemptResult::Ok {
            result: Bytes::from(order(id)),
        })
        .await;
    }

    fn opened_anything(&self) -> bool {
        self.reader.provider.unwrapped() > 0
    }
}

fn json_of(shown: &Inspected) -> serde_json::Value {
    serde_json::from_slice(&shown.json).expect("the payload is shown as JSON")
}

#[tokio::test]
async fn the_request_of_a_call_still_running_is_shown_as_json_by_the_revision_it_ran_under() {
    let rig = Rig::running(INSPECTABLE).await;

    let shown = rig
        .inspect(PayloadPart::Request)
        .await
        .expect("an admin may see it");

    assert_eq!(
        (shown.part, shown.error_type.as_deref(), json_of(&shown)),
        (
            PayloadPart::Request,
            None,
            json!({"sku": "A-1", "quantity": 3})
        )
    );
    assert_eq!(rig.reader.provider.unwrapped(), 1);
}

#[tokio::test]
async fn a_request_that_was_never_enveloped_is_shown_as_it_is_stored() {
    let rig = Rig::running(Setup {
        encrypted: false,
        ..INSPECTABLE
    })
    .await;

    let shown = rig.inspect(PayloadPart::Request).await.expect("shown");

    assert_eq!(json_of(&shown), json!({"sku": "A-1", "quantity": 3}));
    assert!(!rig.opened_anything(), "no envelope, so no key was asked");
}

#[tokio::test]
async fn the_request_of_a_call_that_has_ended_is_refused_because_it_is_no_longer_kept() {
    let rig = Rig::running(INSPECTABLE).await;
    rig.end_ok("o-1").await;

    let refused = rig
        .inspect(PayloadPart::Request)
        .await
        .expect_err("the request is deleted when the call ends");

    assert!(matches!(refused, InspectionRefused::RequestGone));
    assert_eq!(
        refused.to_string(),
        "the request of a call that has ended is no longer kept"
    );
    assert!(!rig.opened_anything());
}

#[tokio::test]
async fn the_result_of_a_call_still_running_is_refused_because_there_is_none_yet() {
    let rig = Rig::running(INSPECTABLE).await;

    let refused = rig
        .inspect(PayloadPart::Result)
        .await
        .expect_err("the call has no result yet");

    assert!(matches!(refused, InspectionRefused::ResultPending));
    assert_eq!(
        refused.to_string(),
        "the call has not ended, so it has no result yet"
    );
    assert!(!rig.opened_anything());
}

#[tokio::test]
async fn the_result_of_a_call_that_ended_ok_is_shown_as_the_json_of_its_response() {
    let rig = Rig::running(INSPECTABLE).await;
    rig.end_ok("o-7").await;

    let shown = rig.inspect(PayloadPart::Result).await.expect("shown");

    assert_eq!(
        (shown.part, shown.error_type.as_deref(), json_of(&shown)),
        (PayloadPart::Result, None, json!({"id": "o-7"}))
    );
}

#[tokio::test]
async fn the_result_of_a_call_that_ended_with_a_declared_error_is_its_payload_with_its_type() {
    let rig = Rig::running(INSPECTABLE).await;
    rig.end_with(AttemptResult::AppError {
        err: AppErrorBlob(Bytes::from(out_of_stock("A-1").encode_to_vec())),
        retryable: false,
    })
    .await;

    let shown = rig.inspect(PayloadPart::Result).await.expect("shown");

    assert_eq!(
        (shown.part, shown.error_type.as_deref(), json_of(&shown)),
        (
            PayloadPart::Result,
            Some("acme.orders.v1.OutOfStock"),
            json!({"sku": "A-1"})
        )
    );
}

#[tokio::test]
async fn the_result_of_a_call_that_ended_with_no_response_and_no_declared_error_has_nothing_to_show()
 {
    let rig = Rig::running(INSPECTABLE).await;
    rig.end_with(AttemptResult::Failed {
        detail: "the responder failed".to_owned(),
        detail_code: "RESPONDER_FAILED".to_owned(),
    })
    .await;

    let refused = rig
        .inspect(PayloadPart::Result)
        .await
        .expect_err("nothing was answered");

    assert!(matches!(refused, InspectionRefused::NoResult));
    assert_eq!(
        refused.to_string(),
        "the call ended with neither a response nor a declared error to show"
    );
}

#[tokio::test]
async fn an_asker_that_is_not_an_admin_is_refused_before_anything_is_read_or_opened() {
    let rig = Rig::running(INSPECTABLE).await;

    let refused = rig
        .inspection()
        .inspect(rig.id, PayloadPart::Request, Clearance::NotAdmin)
        .await
        .expect_err("the role is checked first");

    assert!(matches!(refused, InspectionRefused::NotAdmin));
    assert_eq!(
        refused.to_string(),
        "inspecting a payload needs the admin role"
    );
    assert!(!rig.opened_anything());
}

#[tokio::test]
async fn an_asker_that_is_not_an_admin_learns_nothing_of_a_call_that_does_not_exist() {
    let rig = Rig::running(INSPECTABLE).await;

    let refused = rig
        .inspection()
        .inspect(
            CallId::generate(),
            PayloadPart::Request,
            Clearance::NotAdmin,
        )
        .await
        .expect_err("refused");

    assert!(matches!(refused, InspectionRefused::NotAdmin));
}

#[tokio::test]
async fn an_op_that_is_not_inspectable_in_the_revision_of_the_call_is_refused_before_anything_is_opened()
 {
    let rig = Rig::running(Setup {
        inspectable: false,
        ..INSPECTABLE
    })
    .await;

    let request = rig.inspect(PayloadPart::Request).await;
    rig.end_ok("o-1").await;
    let result = rig.inspect(PayloadPart::Result).await;

    for refused in [request, result] {
        let refused = refused.expect_err("the op is not inspectable");
        assert!(matches!(refused, InspectionRefused::NotInspectable { .. }));
        assert_eq!(
            refused.to_string(),
            "the op acme.orders.v1.Orders/Create is not inspectable in the revision the call ran under"
        );
    }
    assert!(!rig.opened_anything());
}

#[tokio::test]
async fn a_call_that_does_not_exist_is_refused_as_unknown() {
    let rig = Rig::running(INSPECTABLE).await;

    let refused = rig
        .inspection()
        .inspect(CallId::generate(), PayloadPart::Request, Clearance::Admin)
        .await
        .expect_err("no such call");

    assert!(matches!(refused, InspectionRefused::NoSuchCall));
    assert_eq!(refused.to_string(), "no call has this id");
}

#[tokio::test]
async fn a_payload_whose_revision_can_no_longer_tell_it_is_refused_and_never_shown_as_bytes() {
    let rig = Rig::running(Setup {
        revision: 2,
        ..INSPECTABLE
    })
    .await;

    let refused = rig
        .inspect(PayloadPart::Request)
        .await
        .expect_err("revision 2 is not held");

    assert!(matches!(refused, InspectionRefused::Unreadable(_)));
    assert_eq!(
        refused.to_string(),
        "the payload cannot be shown: revision 2 of acme.orders.v1.Orders/Create cannot be read"
    );
    assert!(!rig.opened_anything(), "nothing is opened for it");
}

#[tokio::test]
async fn a_stored_payload_that_is_no_envelope_for_its_place_is_refused_and_never_shown_as_bytes() {
    let rig = Rig::running(INSPECTABLE).await;
    let other_call = CallId::generate().to_string();
    let moved = rig
        .writer
        .seal
        .seal(
            true,
            &Place {
                call_id: &other_call,
                op_id: CREATE,
                tenant: "",
                purpose: Purpose::Result,
                seq: 0,
            },
            Bytes::from(order("o-1")),
        )
        .await
        .expect("sealed");
    rig.end_with(AttemptResult::Ok { result: moved }).await;

    let refused = rig
        .inspect(PayloadPart::Result)
        .await
        .expect_err("the envelope belongs to another call");

    assert!(matches!(refused, InspectionRefused::Unreadable(_)));
}

#[tokio::test]
async fn a_key_the_provider_refuses_is_a_refusal_that_says_the_key_is_unavailable() {
    let rig = Rig::running(INSPECTABLE).await;
    rig.reader
        .provider
        .fail_next_unwraps([ostrel_crypto::ProviderError::Unavailable {
            reason: "the key service is down".to_owned(),
        }]);

    let refused = rig
        .inspect(PayloadPart::Request)
        .await
        .expect_err("the key is unavailable");

    assert!(matches!(
        refused,
        InspectionRefused::KeyUnavailable { transient: true }
    ));
    assert_eq!(
        refused.to_string(),
        "the key for the payload is unavailable"
    );
}

#[tokio::test]
async fn a_key_the_provider_will_not_serve_is_not_transient() {
    let rig = Rig::running(INSPECTABLE).await;
    rig.reader
        .provider
        .fail_next_unwraps([ostrel_crypto::ProviderError::Refused {
            reason: "the key is disabled".to_owned(),
        }]);

    let refused = rig
        .inspect(PayloadPart::Request)
        .await
        .expect_err("the key is refused");

    assert!(matches!(
        refused,
        InspectionRefused::KeyUnavailable { transient: false }
    ));
}

#[tokio::test]
async fn the_items_of_a_stream_are_never_shown_and_the_request_of_a_stream_is_one_of_them() {
    let rig = Rig::running(Setup {
        pattern: ExchangePattern::Channel,
        ..INSPECTABLE
    })
    .await;

    let refused = rig
        .inspect(PayloadPart::Request)
        .await
        .expect_err("a channel has no request message, only items");

    assert!(matches!(refused, InspectionRefused::StreamItems));
    assert_eq!(refused.to_string(), "stream items are never shown");
}

#[tokio::test]
async fn the_branch_results_of_a_broadcast_are_not_shown_as_the_result_of_the_call() {
    let writer = seal_rig();
    let id = CallId::generate();
    let fixture = CallFixture::running_admitting(
        &contract_with_a_declared_error(),
        CallSettings::default(),
        ExchangePattern::RequestResponse,
        |call| {
            call.call_id = id;
            call.record.call_id = id.to_string();
            let policy = call.record.policy.as_mut().expect("the call has a policy");
            policy.inspectable = true;
            policy.dispatch = Dispatch::Broadcast.into();
        },
    )
    .await;
    let reader = reading_rig(&writer);

    let refused = Inspection::new(&fixture.backend, &fixture.latest, &reader.seal)
        .inspect(id, PayloadPart::Result, Clearance::Admin)
        .await
        .expect_err("a Broadcast has branch results, not one result");

    assert!(matches!(refused, InspectionRefused::Broadcast));
    assert_eq!(
        refused.to_string(),
        "the result of a Broadcast is the results of its branches: name a branch"
    );
}

#[tokio::test]
async fn no_answer_of_an_inspection_holds_the_user_token_the_call_forwards() {
    let rig = Rig::running(INSPECTABLE).await;
    let mut answers = vec![
        rig.inspect(PayloadPart::Request).await,
        rig.inspect(PayloadPart::Result).await,
        rig.inspection()
            .inspect(rig.id, PayloadPart::Request, Clearance::NotAdmin)
            .await,
    ];
    rig.end_ok("o-1").await;
    answers.push(rig.inspect(PayloadPart::Request).await);
    answers.push(rig.inspect(PayloadPart::Result).await);

    let mut pieces = Vec::new();
    for answer in &answers {
        match answer {
            Ok(shown) => {
                pieces.push(format!("{shown:?}"));
                pieces.push(String::from_utf8_lossy(&shown.json).into_owned());
            }
            Err(refused) => pieces.push(format!("{refused:?}{refused}")),
        }
    }
    let seen = pieces.concat();

    assert!(answers.iter().any(Result::is_ok), "the scenario shows one");
    assert!(answers.iter().any(Result::is_err), "and refuses one");
    assert!(
        !seen.contains("user-token-marker"),
        "an answer holds the token: {seen}"
    );
}

#[tokio::test]
async fn the_call_an_inspection_reads_is_a_type_with_no_token_and_still_names_its_op_and_tenant() {
    let rig = Rig::running(INSPECTABLE).await;
    let record = rig.fixture.record().await;
    assert!(
        record.forwarded_token.is_some(),
        "the Backend holds the token the inspection must not reach"
    );

    let call = InspectableCall::of_record(record).expect("the record is complete");

    assert_eq!(
        (call.op().to_string(), call.revision(), call.is_terminal()),
        (CREATE.to_owned(), 1, false)
    );
}

/// A Broadcast to the groups `eu` and `us` whose op is inspectable and keeps its payloads in the clear, under the
/// contract that declares an error.
async fn broadcast_of_two() -> (BroadcastFixture, SealRig) {
    let fleet = BroadcastFixture::running_under(
        &contract_with_a_declared_error(),
        &["eu", "us"],
        CallSettings::default(),
        |policy| {
            policy.inspectable = true;
            policy.encrypt_payloads = false;
        },
    )
    .await;
    (fleet, reading_rig(&seal_rig()))
}

async fn branch_ends(fleet: &BroadcastFixture, group: &str, result: AttemptResult) {
    fleet
        .backend
        .complete(&fleet.attempt(group, 1), result, Next::Final)
        .await
        .expect("the branch accepts its result");
}

async fn branch_of(
    fleet: &BroadcastFixture,
    reader: &SealRig,
    group: &str,
) -> Result<Inspected, InspectionRefused> {
    Inspection::new(&fleet.backend, &fleet.latest, &reader.seal)
        .inspect_branch(fleet.call_id, group, Clearance::Admin)
        .await
}

async fn both_branches_end(fleet: &BroadcastFixture) {
    for group in ["eu", "us"] {
        branch_ends(
            fleet,
            group,
            AttemptResult::Ok {
                result: Bytes::from(order(&format!("o-{group}"))),
            },
        )
        .await;
    }
    decided(fleet);
}

/// The Broadcast is over: the collect rule decided it, as a Backend does once every branch has ended.
fn decided(fleet: &BroadcastFixture) {
    let call_id = fleet.call_id.to_string();
    let outcome = |code: OutcomeCode| Outcome {
        code: code.into(),
        call_id: call_id.clone(),
        ..Outcome::default()
    };
    fleet.backend.decide_and_end(
        fleet.call_id,
        outcome(OutcomeCode::Ok),
        &outcome(OutcomeCode::Cancelled),
    );
}

#[tokio::test]
async fn the_result_of_each_branch_of_a_finished_broadcast_is_shown_as_the_json_of_its_response() {
    let (fleet, reader) = broadcast_of_two().await;
    both_branches_end(&fleet).await;

    let eu = branch_of(&fleet, &reader, "eu").await.expect("shown");
    let us = branch_of(&fleet, &reader, "us").await.expect("shown");

    assert_eq!(
        (json_of(&eu), eu.part, eu.error_type),
        (json!({"id": "o-eu"}), PayloadPart::Result, None)
    );
    assert_eq!(json_of(&us), json!({"id": "o-us"}));
}

#[tokio::test]
async fn the_result_of_a_branch_that_ended_with_a_declared_error_is_its_payload_with_its_type() {
    let (fleet, reader) = broadcast_of_two().await;
    branch_ends(
        &fleet,
        "eu",
        AttemptResult::AppError {
            err: AppErrorBlob(Bytes::from(out_of_stock("A-1").encode_to_vec())),
            retryable: false,
        },
    )
    .await;
    branch_ends(
        &fleet,
        "us",
        AttemptResult::Ok {
            result: Bytes::from(order("o-us")),
        },
    )
    .await;
    decided(&fleet);

    let shown = branch_of(&fleet, &reader, "eu").await.expect("shown");

    assert_eq!(
        (shown.error_type.as_deref(), json_of(&shown)),
        (Some("acme.orders.v1.OutOfStock"), json!({"sku": "A-1"}))
    );
}

#[tokio::test]
async fn a_branch_that_ended_with_no_response_and_no_declared_error_has_nothing_to_show() {
    let (fleet, reader) = broadcast_of_two().await;
    branch_ends(
        &fleet,
        "eu",
        AttemptResult::Failed {
            detail: "the responder failed".to_owned(),
            detail_code: "RESPONDER_FAILED".to_owned(),
        },
    )
    .await;
    branch_ends(
        &fleet,
        "us",
        AttemptResult::Ok {
            result: Bytes::from(order("o-us")),
        },
    )
    .await;
    decided(&fleet);

    let refused = branch_of(&fleet, &reader, "eu").await.expect_err("nothing");

    assert!(matches!(refused, InspectionRefused::NoResult));
}

#[tokio::test]
async fn a_group_the_broadcast_has_no_branch_for_is_refused_by_name() {
    let (fleet, reader) = broadcast_of_two().await;
    both_branches_end(&fleet).await;

    let refused = branch_of(&fleet, &reader, "asia").await.expect_err("none");

    assert!(
        matches!(&refused, InspectionRefused::NoSuchBranch { group } if group == "asia"),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        "the Broadcast has no branch for the group `asia`"
    );
}

#[tokio::test]
async fn the_branch_of_a_broadcast_still_running_is_refused_because_its_results_are_not_fixed() {
    let (fleet, reader) = broadcast_of_two().await;
    branch_ends(
        &fleet,
        "eu",
        AttemptResult::Ok {
            result: Bytes::from(order("o-eu")),
        },
    )
    .await;

    let refused = branch_of(&fleet, &reader, "eu").await.expect_err("pending");

    assert!(matches!(refused, InspectionRefused::ResultPending));
}

#[tokio::test]
async fn a_call_that_is_no_broadcast_has_no_branch_to_show() {
    let rig = Rig::running(INSPECTABLE).await;
    rig.end_ok("o-7").await;

    let refused = rig
        .inspection()
        .inspect_branch(rig.id, "eu", Clearance::Admin)
        .await
        .expect_err("a unicast call has no branches");

    assert!(matches!(refused, InspectionRefused::NotABroadcast));
    assert_eq!(
        refused.to_string(),
        "the call is not a Broadcast, so it has no branches"
    );
}

#[tokio::test]
async fn an_asker_that_is_not_an_admin_is_refused_a_branch_before_anything_is_read() {
    let (fleet, reader) = broadcast_of_two().await;
    both_branches_end(&fleet).await;
    fleet.backend.take_calls();

    let refused = Inspection::new(&fleet.backend, &fleet.latest, &reader.seal)
        .inspect_branch(fleet.call_id, "eu", Clearance::NotAdmin)
        .await
        .expect_err("not an admin");

    assert!(matches!(refused, InspectionRefused::NotAdmin));
    assert_eq!(fleet.backend.take_calls(), Vec::new());
}

#[tokio::test]
async fn the_branch_of_an_op_that_is_not_inspectable_is_refused() {
    let fleet = BroadcastFixture::running_under(
        &contract_with_a_declared_error(),
        &["eu", "us"],
        CallSettings::default(),
        |policy| policy.inspectable = false,
    )
    .await;
    let reader = reading_rig(&seal_rig());
    both_branches_end(&fleet).await;

    let refused = branch_of(&fleet, &reader, "eu").await.expect_err("no");

    assert!(matches!(refused, InspectionRefused::NotInspectable { .. }));
}
