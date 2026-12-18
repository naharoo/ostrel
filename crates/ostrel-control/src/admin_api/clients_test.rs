use std::collections::BTreeMap;
use std::num::NonZeroU32;

use axum::http::StatusCode;
use ostrel_auth::client::{ClientAuthMethod, ClientSummary};
use ostrel_core::audit::{Cursor, Page, Paged};
use serde_json::json;

use super::*;
use crate::admin_api::test_support::{
    Queries, app_over, get_json, roleless_token, scripted_read, unreachable_reads, viewer_token,
};

const PATH: &str = "/api/v1/clients";

pub(crate) fn summary() -> ClientSummary {
    ClientSummary {
        id: "orders-app".to_owned(),
        enabled: true,
        labels: BTreeMap::from([("team".to_owned(), "payments".to_owned())]),
        methods: vec![
            ClientAuthMethod::ClientSecret,
            ClientAuthMethod::PrivateKeyJwt,
            ClientAuthMethod::Federation {
                entry: "k8s".to_owned(),
            },
        ],
    }
}

fn first(limit: u32) -> Page {
    Page {
        after: None,
        limit: NonZeroU32::new(limit).unwrap(),
    }
}

fn nothing() -> Paged<ClientSummary> {
    Paged {
        items: Vec::new(),
        next: None,
    }
}

fn listing(
    answer: impl Fn() -> Result<Paged<ClientSummary>, ReadError> + Send + Sync + 'static,
) -> (Router, Queries<Page>) {
    let (clients, queries) = scripted_read(answer);
    (
        app_over(AdminReads {
            clients,
            ..unreachable_reads()
        }),
        queries,
    )
}

#[tokio::test]
async fn a_listing_without_a_query_asks_the_first_fifty_clients() {
    let (app, queries) = listing(|| Ok(nothing()));

    let (status, body) = get_json(app, PATH, &viewer_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"items": []}));
    assert_eq!(queries.received(), vec![first(50)]);
}

#[tokio::test]
async fn a_cursor_and_a_limit_reach_the_read() {
    let (app, queries) = listing(|| Ok(nothing()));

    let (status, _body) = get_json(
        app,
        &format!("{PATH}?cursor=orders-app&limit=7"),
        &viewer_token(),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        queries.received(),
        vec![Page {
            after: Some(Cursor::try_from("orders-app").unwrap()),
            limit: NonZeroU32::new(7).unwrap(),
        }]
    );
}

#[tokio::test]
async fn a_parameter_the_route_does_not_take_is_refused_and_nothing_is_read() {
    let (app, queries) = listing(|| Ok(nothing()));

    let (status, body) = get_json(app, &format!("{PATH}?label=x"), &viewer_token()).await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["detail"], "the query has an unknown parameter `label`");
    assert_eq!(queries.received(), Vec::new());
}

#[tokio::test]
async fn a_client_is_its_id_labels_and_the_names_of_its_methods() {
    let (app, _queries) = listing(|| {
        let mut disabled = summary();
        disabled.id = "off".to_owned();
        disabled.enabled = false;
        disabled.labels = BTreeMap::new();
        disabled.methods = Vec::new();
        Ok(Paged {
            items: vec![summary(), disabled],
            next: Some(Cursor::try_from("off").unwrap()),
        })
    });

    let (status, body) = get_json(app, PATH, &viewer_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({
            "items": [
                {
                    "clientId": "orders-app",
                    "enabled": true,
                    "labels": {"team": "payments"},
                    "methods": ["client_secret", "private_key_jwt", "federation:k8s"],
                },
                {
                    "clientId": "off",
                    "enabled": false,
                    "labels": {},
                    "methods": [],
                },
            ],
            "next": "off",
        })
    );
}

#[tokio::test]
async fn a_token_that_grants_no_role_reads_nothing() {
    let (app, queries) = listing(|| Ok(nothing()));

    let (status, _body) = get_json(app, PATH, &roleless_token()).await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(queries.received(), Vec::new());
}

#[tokio::test]
async fn a_read_that_failed_is_answered_as_it_failed() {
    for (error, status) in [
        (
            ReadError::Invalid("the cursor was not issued".to_owned()),
            StatusCode::BAD_REQUEST,
        ),
        (
            ReadError::Unavailable("the Backend did not answer".to_owned()),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            ReadError::Internal("the clients could not be read".to_owned()),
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
