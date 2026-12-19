use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::time::Duration;

use axum::http::StatusCode;
use ostrel_core::audit::{Cursor, Page, Paged};
use ostrel_core::membership_listing::{RegFilter, Registration, RegistrationInfo};
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_values::{NodeId, Ts};
use serde_json::json;

use super::*;
use crate::admin_api::test_support::{
    Queries, app_over, get_json, get_text, roleless_token, scripted_read, unreachable_reads,
    viewer_token,
};

type RegistrationsQuery = (RegFilter, Page);

const REG: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";
const NODE: &str = "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const CREATE: &str = "acme.orders.v1.Orders/Create";
const CANCEL: &str = "acme.orders.v1.Orders/Cancel";
const PATH: &str = "/api/v1/registrations";
const SESSION: &str = "session-planted-4f1c9a";

pub(crate) fn info() -> RegistrationInfo {
    RegistrationInfo {
        registration: Registration {
            reg_id: REG.parse().unwrap(),
            client_id: "orders-app".to_owned(),
            session_id: SESSION.try_into().unwrap(),
            node_id: NODE.parse().unwrap(),
            group: "blue".parse().unwrap(),
            ops: vec![CREATE.parse().unwrap(), CANCEL.parse().unwrap()],
            capacity: 8,
            labels: BTreeMap::from([("zone".to_owned(), "a".to_owned())]),
            lease_ttl: Duration::from_secs(30),
            sdk: Some("ostrel-rust/1.4.2".to_owned()),
        },
        advertised_credits: 5,
        expires_at: Ts::try_from(1_800_000_030_000_000).unwrap(),
    }
}

fn first(limit: u32) -> Page {
    Page {
        after: None,
        limit: NonZeroU32::new(limit).unwrap(),
    }
}

fn nothing() -> Paged<RegistrationInfo> {
    Paged {
        items: Vec::new(),
        next: None,
    }
}

fn listing(
    answer: impl Fn() -> Result<Paged<RegistrationInfo>, ReadError> + Send + Sync + 'static,
) -> (Router, Queries<RegistrationsQuery>) {
    let (registrations, queries) = scripted_read(answer);
    (
        app_over(AdminReads {
            registrations,
            ..unreachable_reads()
        }),
        queries,
    )
}

#[tokio::test]
async fn a_listing_without_a_query_asks_the_first_fifty_registrations_of_every_group() {
    let (app, queries) = listing(|| Ok(nothing()));

    let (status, body) = get_json(app, PATH, &viewer_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"items": []}));
    assert_eq!(queries.received(), vec![(RegFilter::default(), first(50))]);
}

#[tokio::test]
async fn every_filter_cursor_and_limit_reaches_the_read() {
    let (app, queries) = listing(|| Ok(nothing()));

    let (status, _body) = get_json(
        app,
        &format!("{PATH}?op={CREATE}&group=blue&node={NODE}&cursor={REG}&limit=7"),
        &viewer_token(),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        queries.received(),
        vec![(
            RegFilter {
                op: Some(CREATE.parse::<OpId>().unwrap()),
                group: Some("blue".parse().unwrap()),
                node: Some(NODE.parse::<NodeId>().unwrap()),
            },
            Page {
                after: Some(Cursor::try_from(REG).unwrap()),
                limit: NonZeroU32::new(7).unwrap(),
            }
        )]
    );
}

#[tokio::test]
async fn an_op_group_or_node_that_is_not_one_is_refused_and_nothing_is_read() {
    for (query, detail) in [
        ("op=nope", "the `op` is not an op id: "),
        ("group=", "the query's `group` is empty"),
        ("node=nope", "the `node` is not a node id: "),
    ] {
        let (app, queries) = listing(|| Ok(nothing()));

        let (status, body) = get_json(app, &format!("{PATH}?{query}"), &viewer_token()).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        assert!(
            body["detail"].as_str().unwrap().starts_with(detail),
            "{query}: {body}"
        );
        assert_eq!(queries.received(), Vec::new(), "{query}");
    }
}

#[tokio::test]
async fn a_registration_is_its_fields_in_camel_case_and_the_cursor_goes_on() {
    let (app, _queries) = listing(|| {
        Ok(Paged {
            items: vec![info()],
            next: Some(Cursor::try_from(REG).unwrap()),
        })
    });

    let (status, body) = get_json(app, PATH, &viewer_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({
            "items": [{
                "regId": REG,
                "clientId": "orders-app",
                "nodeId": NODE,
                "group": "blue",
                "ops": [CREATE, CANCEL],
                "capacity": 8,
                "advertisedCredits": 5,
                "labels": {"zone": "a"},
                "sdk": "ostrel-rust/1.4.2",
                "leaseTtlUs": 30_000_000,
                "leaseExpiresAtUnixUs": 1_800_000_030_000_000_i64,
            }],
            "next": REG,
        })
    );
}

#[tokio::test]
async fn a_registration_whose_session_declared_no_sdk_shows_none() {
    let (app, _queries) = listing(|| {
        let mut declared = info();
        declared.registration.sdk = None;
        Ok(Paged {
            items: vec![declared],
            next: None,
        })
    });

    let (_status, body) = get_json(app, PATH, &viewer_token()).await;

    assert_eq!(body["items"][0]["regId"], REG);
    assert_eq!(body["items"][0].get("sdk"), None);
}

#[tokio::test]
async fn the_session_of_a_registration_is_found_nowhere_in_the_answer() {
    let (app, _queries) = listing(|| {
        Ok(Paged {
            items: vec![info()],
            next: None,
        })
    });

    let (_status, text) = get_text(app, PATH, &viewer_token()).await;

    assert!(text.contains(REG), "{text}");
    assert!(!text.contains(SESSION), "{text}");
}

#[tokio::test]
async fn a_token_that_grants_no_role_reads_nothing() {
    let (app, queries) = listing(|| Ok(nothing()));

    let (status, _body) = get_json(app, PATH, &roleless_token()).await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(queries.received(), Vec::new());
}

#[tokio::test]
async fn a_cursor_the_backend_refuses_is_a_bad_request() {
    let (app, _queries) =
        listing(|| Err(ReadError::Invalid("the cursor was not issued".to_owned())));

    let (status, body) = get_json(app, &format!("{PATH}?cursor=x"), &viewer_token()).await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["detail"], "the cursor was not issued");
}

#[tokio::test]
async fn a_backend_that_did_not_answer_is_unavailable_and_a_failure_is_internal() {
    for (error, status) in [
        (
            ReadError::Unavailable("the Backend did not answer".to_owned()),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            ReadError::Internal("the registrations could not be read".to_owned()),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    ] {
        let detail = error.to_string();
        let (app, _queries) = listing(move || Err(error.clone()));

        let (answered, body) = get_json(app, PATH, &viewer_token()).await;

        assert_eq!(answered, status);
        assert_eq!(body["detail"], detail);
    }
}
