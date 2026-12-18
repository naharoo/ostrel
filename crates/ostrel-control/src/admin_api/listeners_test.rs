use std::num::NonZeroU32;

use axum::http::StatusCode;
use ostrel_config::{ClusterConfig, ListenerConfig};
use ostrel_core::audit::{Cursor, Page, Paged};
use serde_json::json;

use super::*;
use crate::admin_api::test_support::{
    Queries, app_over, get_json, get_text, roleless_token, scripted_read, unreachable_reads,
    viewer_token,
};

const PATH: &str = "/api/v1/listeners";
const PLANTED_KEY_FILE: &str = "/etc/planted-3f9a1c/server.key";
const PLANTED_CERT_FILE: &str = "/etc/planted-3f9a1c/server.crt";

const CONFIG: &str = "\
cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:7700
  - name: public
    kind: http
    bind: 0.0.0.0:8443
    expose: [public, partner]
    require_client_auth: false
    accept_user_auth: false
    tls:
      cert_file: /etc/planted-3f9a1c/server.crt
      key_file: /etc/planted-3f9a1c/server.key
";

pub(crate) fn configured() -> Vec<ListenerConfig> {
    ClusterConfig::from_yaml(CONFIG)
        .expect("the fixture's config parses")
        .listeners
}

fn first(limit: u32) -> Page {
    Page {
        after: None,
        limit: NonZeroU32::new(limit).unwrap(),
    }
}

fn nothing() -> Paged<ListenerConfig> {
    Paged {
        items: Vec::new(),
        next: None,
    }
}

fn listing(
    answer: impl Fn() -> Result<Paged<ListenerConfig>, ReadError> + Send + Sync + 'static,
) -> (Router, Queries<Page>) {
    let (listeners, queries) = scripted_read(answer);
    (
        app_over(AdminReads {
            listeners,
            ..unreachable_reads()
        }),
        queries,
    )
}

#[tokio::test]
async fn a_listing_without_a_query_asks_the_first_fifty_listeners() {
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
        &format!("{PATH}?cursor=internal&limit=7"),
        &viewer_token(),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        queries.received(),
        vec![Page {
            after: Some(Cursor::try_from("internal").unwrap()),
            limit: NonZeroU32::new(7).unwrap(),
        }]
    );
}

#[tokio::test]
async fn a_parameter_the_route_does_not_take_is_refused_and_nothing_is_read() {
    let (app, queries) = listing(|| Ok(nothing()));

    let (status, body) = get_json(app, &format!("{PATH}?kind=grpc"), &viewer_token()).await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["detail"], "the query has an unknown parameter `kind`");
    assert_eq!(queries.received(), Vec::new());
}

#[tokio::test]
async fn a_listener_is_its_name_kind_bind_labels_and_auth_requirements() {
    let (app, _queries) = listing(|| {
        Ok(Paged {
            items: configured(),
            next: Some(Cursor::try_from("public").unwrap()),
        })
    });

    let (status, body) = get_json(app, PATH, &viewer_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({
            "items": [
                {
                    "name": "internal",
                    "kind": "grpc",
                    "bind": "127.0.0.1:7700",
                    "expose": ["internal"],
                    "requireClientAuth": true,
                    "acceptUserAuth": true,
                    "tls": false,
                },
                {
                    "name": "public",
                    "kind": "http",
                    "bind": "0.0.0.0:8443",
                    "expose": ["public", "partner"],
                    "requireClientAuth": false,
                    "acceptUserAuth": false,
                    "tls": true,
                },
            ],
            "next": "public",
        })
    );
}

#[tokio::test]
async fn the_files_of_a_listeners_tls_are_found_nowhere_in_the_answer() {
    let (app, _queries) = listing(|| {
        Ok(Paged {
            items: configured(),
            next: None,
        })
    });

    let (_status, text) = get_text(app, PATH, &viewer_token()).await;

    assert!(text.contains("\"public\""), "{text}");
    assert!(!text.contains(PLANTED_KEY_FILE), "{text}");
    assert!(!text.contains(PLANTED_CERT_FILE), "{text}");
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
            ReadError::Internal("the listeners could not be read".to_owned()),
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
