use std::num::NonZeroU32;

use axum::http::StatusCode;
use ostrel_core::audit::{Cursor, Page, Paged};
use ostrel_core::contract_listing::{ContractOp, ContractView, RevisionMeta, RevisionNumber};
use ostrel_gateway_proto::identifiers::ContractPackage;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_values::Ts;
use serde_json::json;

use super::*;
use crate::admin_api::test_support::{
    Queries, app_over, content_hash, get_json, roleless_token, scripted_read, unreachable_reads,
    viewer_token,
};

const PACKAGE: &str = "acme.orders.v1";
const PATH: &str = "/api/v1/contracts/acme.orders.v1/revisions";

pub(crate) fn number(number: u32) -> RevisionNumber {
    RevisionNumber::try_from(number).unwrap()
}

pub(crate) fn meta(revision: u32, forced: bool) -> RevisionMeta {
    RevisionMeta {
        package: PACKAGE.parse().unwrap(),
        revision: number(revision),
        content_hash: content_hash(),
        pushed_by: "orders-team".to_owned(),
        pushed_at: Ts::try_from(1_800_000_000_000_000).unwrap(),
        forced,
        change_summary: "a secret summary".to_owned(),
    }
}

pub(crate) fn view() -> ContractView {
    ContractView {
        package: PACKAGE.parse().unwrap(),
        revision: number(2),
        content_hash: "sha256:abc".to_owned(),
        pushed_by: "orders-team".to_owned(),
        pushed_at: Ts::try_from(1_800_000_000_000_000).unwrap(),
        forced: false,
        proto: None,
        ops: vec![ContractOp {
            id: "acme.orders.v1.Orders/Create".parse().unwrap(),
            pattern: ExchangePattern::RequestResponse,
            deprecated: false,
            valid: true,
        }],
    }
}

fn first(limit: u32) -> Page {
    Page {
        after: None,
        limit: NonZeroU32::new(limit).unwrap(),
    }
}

type History = Option<Paged<RevisionMeta>>;

fn history(
    answer: impl Fn() -> Result<History, ReadError> + Send + Sync + 'static,
) -> (Router, Queries<(ContractPackage, Page)>) {
    let (revisions, queries) = scripted_read(answer);
    (
        app_over(AdminReads {
            revisions,
            ..unreachable_reads()
        }),
        queries,
    )
}

fn revision(
    answer: impl Fn() -> Result<Option<ContractView>, ReadError> + Send + Sync + 'static,
) -> (Router, Queries<(ContractPackage, RevisionNumber)>) {
    let (revision, queries) = scripted_read(answer);
    (
        app_over(AdminReads {
            revision,
            ..unreachable_reads()
        }),
        queries,
    )
}

#[tokio::test]
async fn a_history_without_a_query_asks_the_first_fifty_revisions_of_the_package() {
    let (app, queries) = history(|| {
        Ok(Some(Paged {
            items: Vec::new(),
            next: None,
        }))
    });

    let (status, body) = get_json(app, PATH, &viewer_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"items": []}));
    assert_eq!(
        queries.received(),
        vec![(PACKAGE.parse().unwrap(), first(50))]
    );
}

#[tokio::test]
async fn a_cursor_and_a_limit_reach_the_read_and_a_filter_is_refused() {
    let (app, queries) = history(|| Ok(None));
    let (_status, _body) = get_json(
        app,
        &format!("{PATH}?cursor=0000000002&limit=7"),
        &viewer_token(),
    )
    .await;
    assert_eq!(
        queries.received(),
        vec![(
            PACKAGE.parse().unwrap(),
            Page {
                after: Some(Cursor::try_from("0000000002").unwrap()),
                limit: NonZeroU32::new(7).unwrap(),
            }
        )]
    );

    let (app, queries) = history(|| Ok(None));
    let (status, body) = get_json(app, &format!("{PATH}?op=x"), &viewer_token()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["detail"], "the query has an unknown parameter `op`");
    assert_eq!(queries.received(), Vec::new());
}

#[tokio::test]
async fn a_revision_in_the_history_shows_its_number_hash_author_time_and_whether_it_was_forced() {
    let (app, _queries) = history(|| {
        Ok(Some(Paged {
            items: vec![meta(1, false), meta(2, true)],
            next: Some(Cursor::try_from("0000000002").unwrap()),
        }))
    });

    let (status, body) = get_json(app, PATH, &viewer_token()).await;

    let hash = content_hash().as_str().to_owned();
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({
            "items": [
                {
                    "revision": 1,
                    "contentHash": hash,
                    "pushedBy": "orders-team",
                    "pushedAtUnixUs": 1_800_000_000_000_000_i64,
                    "forced": false,
                },
                {
                    "revision": 2,
                    "contentHash": hash,
                    "pushedBy": "orders-team",
                    "pushedAtUnixUs": 1_800_000_000_000_000_i64,
                    "forced": true,
                },
            ],
            "next": "0000000002",
        })
    );
}

#[tokio::test]
async fn the_history_of_a_package_nobody_pushed_is_not_found() {
    let (app, _queries) = history(|| Ok(None));

    let (status, body) = get_json(app, PATH, &viewer_token()).await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["detail"], "no contract has this package");
}

#[tokio::test]
async fn a_package_that_is_not_one_has_no_history_and_nothing_is_read() {
    let (app, queries) = history(|| Ok(None));

    let (status, body) = get_json(
        app,
        "/api/v1/contracts/Not%20A%20Package/revisions",
        &viewer_token(),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["detail"], "no contract has this package");
    assert_eq!(queries.received(), Vec::new());
}

#[tokio::test]
async fn a_revision_is_shown_as_the_detail_of_a_contract() {
    let (app, queries) = revision(|| Ok(Some(view())));

    let (status, body) = get_json(app, &format!("{PATH}/2"), &viewer_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({
            "package": PACKAGE,
            "revision": 2,
            "contentHash": "sha256:abc",
            "pushedBy": "orders-team",
            "pushedAtUnixUs": 1_800_000_000_000_000_i64,
            "forced": false,
            "opCount": 1,
            "deprecatedOpCount": 0,
            "ops": [{
                "op": "acme.orders.v1.Orders/Create",
                "pattern": "REQUEST_RESPONSE",
                "deprecated": false,
                "valid": true,
            }],
        })
    );
    assert_eq!(
        queries.received(),
        vec![(PACKAGE.parse().unwrap(), number(2))]
    );
}

#[tokio::test]
async fn a_revision_that_does_not_exist_or_that_retention_removed_is_not_found() {
    let (app, _queries) = revision(|| Ok(None));

    let (status, body) = get_json(app, &format!("{PATH}/9"), &viewer_token()).await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["detail"], "no revision has this number");
}

#[tokio::test]
async fn a_number_that_is_not_a_revision_number_is_not_found_and_nothing_is_read() {
    for number in ["0", "-1", "one", "4294967296", "1.5"] {
        let (app, queries) = revision(|| Ok(Some(view())));

        let (status, body) = get_json(app, &format!("{PATH}/{number}"), &viewer_token()).await;

        assert_eq!(status, StatusCode::NOT_FOUND, "{number}");
        assert_eq!(body["detail"], "no revision has this number", "{number}");
        assert_eq!(queries.received(), Vec::new(), "{number}");
    }
}

#[tokio::test]
async fn a_token_that_grants_no_role_reads_nothing() {
    let (app, queries) = history(|| Ok(None));
    let (status, _body) = get_json(app, PATH, &roleless_token()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(queries.received(), Vec::new());

    let (app, queries) = revision(|| Ok(None));
    let (status, _body) = get_json(app, &format!("{PATH}/1"), &roleless_token()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(queries.received(), Vec::new());
}

#[tokio::test]
async fn a_read_that_failed_answers_by_what_failed() {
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
            ReadError::Internal("the revisions could not be read".to_owned()),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    ] {
        let text = error.to_string();
        let listed = error.clone();
        let (app, _queries) = history(move || Err(listed.clone()));
        let (answered, body) = get_json(app, PATH, &viewer_token()).await;
        assert_eq!(answered, status);
        assert_eq!(body["detail"], text);

        let (app, _queries) = revision(move || Err(error.clone()));
        let (answered, body) = get_json(app, &format!("{PATH}/1"), &viewer_token()).await;
        assert_eq!(answered, status);
        assert_eq!(body["detail"], text);
    }
}

#[tokio::test]
async fn the_change_summary_of_a_revision_is_found_nowhere_in_the_history() {
    let (app, _queries) = history(|| {
        Ok(Some(Paged {
            items: vec![meta(1, false)],
            next: None,
        }))
    });

    let (status, body) = get_json(app, PATH, &viewer_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert!(!body.to_string().contains("secret summary"), "{body}");
}

#[tokio::test]
async fn the_detail_of_a_revision_carries_the_source_of_that_revision_when_it_has_one() {
    let (app, _queries) = revision(|| {
        Ok(Some(ContractView {
            proto: Some("syntax = \"proto3\";\n\npackage acme.orders.v1;\n".to_owned()),
            ..view()
        }))
    });

    let (status, body) = get_json(
        app,
        "/api/v1/contracts/acme.orders.v1/revisions/2",
        &viewer_token(),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["proto"],
        "syntax = \"proto3\";\n\npackage acme.orders.v1;\n"
    );
}
