use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::header::AUTHORIZATION;
use axum::http::{Method, Request, StatusCode};
use ostrel_config::ConfigDuration;
use ostrel_core::audit::AuditLog;
use ostrel_core::call_listing::{Cursor, Page, Paged};
use ostrel_core::membership_listing::GroupInfo;
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_registry::op_policy::{PolicyField, SourceLayer, Sourced, builtin_policy};
use ostrel_registry::pipeline::RevisionNumber;
use ostrel_values::Ts;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::*;
use crate::admin_api::test_support::assert_refused_for_want_of_a_role;
use crate::admin_api::test_support::{
    Queries, control_auth, now, scripted_check, scripted_push, scripted_read, unreachable_read,
    unreachable_reads, unreachable_writes, viewer_token,
};

const OP: &str = "acme.orders.v1.Orders/Create";
const OTHER_OP: &str = "acme.orders.v1.Orders/Cancel";

pub(crate) fn view(op: &str) -> OpView {
    OpView {
        id: op.parse::<OpId>().unwrap(),
        contract: "acme.orders.v1".parse().unwrap(),
        revision: RevisionNumber::try_from(3_u32).unwrap(),
        pattern: ExchangePattern::RequestResponse,
        deprecated: false,
        invalid_reasons: Vec::new(),
        policy: Some(builtin_policy()),
        groups: vec![
            GroupInfo {
                group: "billing".parse().unwrap(),
                live_registrations: 2,
                advertised_credits: 7,
                running_attempts: 1,
                local_registrations: 0,
                local_credits: 0,
            },
            GroupInfo {
                group: "audit".parse().unwrap(),
                live_registrations: 1,
                advertised_credits: 3,
                running_attempts: 0,
                local_registrations: 0,
                local_credits: 0,
            },
        ],
    }
}

fn app(ops: Read<Page, Paged<OpView>>, op: Read<OpId, Option<OpView>>) -> Router {
    let (check, _) = scripted_check(|| unreachable!("no check is asked"));
    let (push, _) = scripted_push(|| unreachable!("no push is asked"));
    router(AdminApiState {
        source: test_support::source(1_000, &[]),
        failures: AuthFailures::default(),
        auth: Arc::new(control_auth()),
        check,
        push,
        now: Arc::new(now),
        audit: Arc::new(AuditLog::log_only(Arc::new(|| {
            Some(Ts::try_from(1_800_000_000_000_000).unwrap())
        }))),
        writes: unreachable_writes(),
        reads: AdminReads {
            ops,
            op,
            ..unreachable_reads()
        },
    })
}

fn listing(
    answer: impl Fn() -> Result<Paged<OpView>, ReadError> + Send + Sync + 'static,
) -> (Router, Queries<Page>) {
    let (ops, queries) = scripted_read(answer);
    (app(ops, unreachable_read()), queries)
}

fn detail(
    answer: impl Fn() -> Result<Option<OpView>, ReadError> + Send + Sync + 'static,
) -> (Router, Queries<OpId>) {
    let (op, queries) = scripted_read(answer);
    (app(unreachable_read(), op), queries)
}

async fn get(app: Router, path: &str) -> (StatusCode, Value) {
    let token = viewer_token();
    let mut request = Request::builder()
        .method(Method::GET)
        .uri(path)
        .header(AUTHORIZATION, format!("Bearer {}", token.expose()))
        .body(Body::empty())
        .unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([10, 0, 0, 1], 40_000))));
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

#[tokio::test]
async fn the_ops_are_listed_with_their_pattern_policy_summary_and_live_members() {
    let (app, queries) = listing(|| {
        Ok(Paged {
            items: vec![view(OP)],
            next: Some(Cursor::try_from(OP).unwrap()),
        })
    });

    let (status, body) = get(app, "/api/v1/ops?limit=1").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        queries.received(),
        vec![Page {
            after: None,
            limit: NonZeroU32::new(1).unwrap()
        }]
    );
    assert_eq!(
        body,
        json!({
            "items": [{
                "op": OP,
                "contract": "acme.orders.v1",
                "revision": 3,
                "pattern": "REQUEST_RESPONSE",
                "deprecated": false,
                "valid": true,
                "dispatch": "UNICAST",
                "delivery": "AT_MOST_ONCE",
                "expose": ["internal"],
                "liveGroups": 2,
                "liveRegistrations": 3,
            }],
            "next": OP,
        })
    );
}

#[tokio::test]
async fn an_op_that_is_invalid_lists_as_invalid_and_without_a_policy_that_does_not_read() {
    let mut broken = view(OTHER_OP);
    broken.policy = None;
    broken.invalid_reasons = vec!["the options do not decode".to_owned()];
    let (app, _) = listing(move || {
        Ok(Paged {
            items: vec![broken.clone()],
            next: None,
        })
    });

    let (_, body) = get(app, "/api/v1/ops").await;

    assert_eq!(
        body,
        json!({"items": [{
            "op": OTHER_OP,
            "contract": "acme.orders.v1",
            "revision": 3,
            "pattern": "REQUEST_RESPONSE",
            "deprecated": false,
            "valid": false,
            "liveGroups": 2,
            "liveRegistrations": 3,
        }]})
    );
}

#[tokio::test]
async fn an_op_names_the_layer_that_supplied_every_field_of_its_effective_policy() {
    let mut policy = builtin_policy();
    policy.timeout = Sourced::new(ConfigDuration::from_secs(5), SourceLayer::Op);
    policy.expose = Sourced::new(vec!["public".to_owned()], SourceLayer::Service);
    policy.group_max_in_flight.per_group.insert(
        "billing".parse().unwrap(),
        Sourced::new(4, SourceLayer::GroupOverride),
    );
    let mut with_policy = view(OP);
    with_policy.policy = Some(policy);
    let (app, queries) = detail(move || Ok(Some(with_policy.clone())));

    let (status, body) = get(app, "/api/v1/ops/acme.orders.v1.Orders%2FCreate").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(queries.received(), vec![OP.parse::<OpId>().unwrap()]);
    let fields = body["policy"]["fields"].as_object().unwrap();
    assert_eq!(
        fields
            .keys()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>(),
        PolicyField::ALL
            .iter()
            .map(|field| field.path().to_owned())
            .collect()
    );
    assert_eq!(fields["timeout"], json!({"value": "5s", "source": "op"}));
    assert_eq!(
        fields["expose"],
        json!({"value": ["public"], "source": "service"})
    );
    assert_eq!(
        fields["dispatch"],
        json!({"value": "UNICAST", "source": "builtin"})
    );
    assert_eq!(
        body["policy"]["groupMaxInFlight"],
        json!({"billing": {"value": 4, "source": "group_override"}})
    );
}

#[tokio::test]
async fn an_op_shows_the_instance_labels_it_prefers_and_how_long_a_registration_without_them_waits()
{
    let mut policy = builtin_policy();
    policy.group_selection.prefer_instance_labels = Sourced::new(
        [("zone".to_owned(), "b".to_owned())].into_iter().collect(),
        SourceLayer::Op,
    );
    policy.group_selection.prefer_instance_wait =
        Sourced::new(ConfigDuration::from_secs(3), SourceLayer::Service);
    let mut preferring = view(OP);
    preferring.policy = Some(policy);
    let (app, _queries) = detail(move || Ok(Some(preferring.clone())));

    let (status, body) = get(app, "/api/v1/ops/acme.orders.v1.Orders%2FCreate").await;

    assert_eq!(status, StatusCode::OK);
    let fields = &body["policy"]["fields"];
    assert_eq!(
        fields[PolicyField::GroupSelectionPreferInstanceLabels.path()],
        json!({"value": {"zone": "b"}, "source": "op"})
    );
    assert_eq!(
        fields[PolicyField::GroupSelectionPreferInstanceWait.path()],
        json!({"value": "3s", "source": "service"})
    );
}

#[tokio::test]
async fn an_op_lists_its_live_groups_and_the_reasons_it_is_invalid() {
    let mut broken = view(OP);
    broken.policy = None;
    broken.invalid_reasons = vec!["the options do not decode".to_owned()];
    let (app, _) = detail(move || Ok(Some(broken.clone())));

    let (_, body) = get(app, "/api/v1/ops/acme.orders.v1.Orders%2FCreate").await;

    assert_eq!(body["valid"], false);
    assert_eq!(body["invalidReasons"], json!(["the options do not decode"]));
    assert!(body.get("policy").is_none());
    assert_eq!(
        body["groups"],
        json!([
            {"group": "audit", "liveRegistrations": 1, "advertisedCredits": 3, "runningAttempts": 0},
            {"group": "billing", "liveRegistrations": 2, "advertisedCredits": 7, "runningAttempts": 1},
        ])
    );
}

#[tokio::test]
async fn an_op_nobody_holds_and_an_id_that_is_no_op_id_are_each_not_found() {
    let (app, queries) = detail(|| Ok(None));
    let (status, body) = get(app, "/api/v1/ops/acme.orders.v1.Orders%2FCreate").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["detail"], "no op has this id");
    assert_eq!(queries.received().len(), 1);

    let (app, queries) = detail(|| unreachable!("a malformed id reaches no read"));
    let (status, body) = get(app, "/api/v1/ops/not-an-op").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["detail"], "no op has this id");
    assert_eq!(queries.received(), Vec::<OpId>::new());
}

#[tokio::test]
async fn a_token_that_grants_no_role_is_refused_the_ops_and_nothing_is_read() {
    let (app, queries) = listing(|| {
        Ok(Paged {
            items: Vec::new(),
            next: None,
        })
    });

    assert_refused_for_want_of_a_role(app, "/api/v1/ops").await;

    assert_eq!(queries.received(), Vec::new());
}

#[tokio::test]
async fn a_token_that_grants_no_role_is_refused_an_op_and_nothing_is_read() {
    let (app, queries) = detail(|| Ok(None));

    assert_refused_for_want_of_a_role(app, "/api/v1/ops/acme.orders.v1.Orders%2FCreate").await;

    assert_eq!(queries.received(), Vec::new());
}
