use std::num::NonZeroU32;

use axum::http::StatusCode;
use ostrel_core::audit::{Cursor, Page, Paged};
use ostrel_core::contract_listing::{ContractOp, ContractView, RevisionNumber};
use ostrel_gateway_proto::identifiers::ContractPackage;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_values::Ts;
use serde_json::json;

use super::*;
use crate::admin_api::test_support::{
    Queries, app_over, get_json, roleless_token, scripted_read, unreachable_reads, viewer_token,
};

const PACKAGE: &str = "acme.orders.v1";
const PATH: &str = "/api/v1/contracts";
const DETAIL_PATH: &str = "/api/v1/contracts/acme.orders.v1";

pub(crate) fn view() -> ContractView {
    ContractView {
        package: PACKAGE.parse().unwrap(),
        revision: RevisionNumber::try_from(3).unwrap(),
        content_hash: "sha256:abc".to_owned(),
        pushed_by: "orders-team".to_owned(),
        pushed_at: Ts::try_from(1_800_000_000_000_000).unwrap(),
        forced: true,
        proto: None,
        ops: vec![
            ContractOp {
                id: "acme.orders.v1.Orders/Create".parse().unwrap(),
                pattern: ExchangePattern::RequestResponse,
                deprecated: false,
                valid: true,
            },
            ContractOp {
                id: "acme.orders.v1.Orders/Watch".parse().unwrap(),
                pattern: ExchangePattern::RequestStream,
                deprecated: true,
                valid: false,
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

fn nothing() -> Paged<ContractView> {
    Paged {
        items: Vec::new(),
        next: None,
    }
}

fn listing(
    answer: impl Fn() -> Result<Paged<ContractView>, ReadError> + Send + Sync + 'static,
) -> (Router, Queries<Page>) {
    let (contracts, queries) = scripted_read(answer);
    (
        app_over(AdminReads {
            contracts,
            ..unreachable_reads()
        }),
        queries,
    )
}

fn detail(
    answer: impl Fn() -> Result<Option<ContractView>, ReadError> + Send + Sync + 'static,
) -> (Router, Queries<ContractPackage>) {
    let (contract, queries) = scripted_read(answer);
    (
        app_over(AdminReads {
            contract,
            ..unreachable_reads()
        }),
        queries,
    )
}

#[tokio::test]
async fn a_listing_without_a_query_asks_the_first_fifty_contracts() {
    let (app, queries) = listing(|| Ok(nothing()));

    let (status, body) = get_json(app, PATH, &viewer_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"items": []}));
    assert_eq!(queries.received(), vec![first(50)]);
}

#[tokio::test]
async fn a_cursor_and_a_limit_reach_the_read_and_a_filter_is_refused() {
    let (app, queries) = listing(|| Ok(nothing()));
    let (status, _body) = get_json(
        app,
        &format!("{PATH}?cursor={PACKAGE}&limit=7"),
        &viewer_token(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        queries.received(),
        vec![Page {
            after: Some(Cursor::try_from(PACKAGE).unwrap()),
            limit: NonZeroU32::new(7).unwrap(),
        }]
    );

    let (app, queries) = listing(|| Ok(nothing()));
    let (status, body) = get_json(app, &format!("{PATH}?op=x"), &viewer_token()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["detail"], "the query has an unknown parameter `op`");
    assert_eq!(queries.received(), Vec::new());
}

#[tokio::test]
async fn a_contract_in_the_list_counts_its_ops_and_its_deprecated_ops_and_the_cursor_goes_on() {
    let (app, _queries) = listing(|| {
        Ok(Paged {
            items: vec![view()],
            next: Some(Cursor::try_from(PACKAGE).unwrap()),
        })
    });

    let (status, body) = get_json(app, PATH, &viewer_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({
            "items": [{
                "package": PACKAGE,
                "revision": 3,
                "contentHash": "sha256:abc",
                "pushedBy": "orders-team",
                "pushedAtUnixUs": 1_800_000_000_000_000_i64,
                "forced": true,
                "opCount": 2,
                "deprecatedOpCount": 1,
            }],
            "next": PACKAGE,
        })
    );
}

#[tokio::test]
async fn the_detail_of_a_contract_lists_its_ops_with_pattern_deprecation_and_validity() {
    let (app, queries) = detail(|| Ok(Some(view())));

    let (status, body) = get_json(app, DETAIL_PATH, &viewer_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({
            "package": PACKAGE,
            "revision": 3,
            "contentHash": "sha256:abc",
            "pushedBy": "orders-team",
            "pushedAtUnixUs": 1_800_000_000_000_000_i64,
            "forced": true,
            "opCount": 2,
            "deprecatedOpCount": 1,
            "ops": [
                {
                    "op": "acme.orders.v1.Orders/Create",
                    "pattern": "REQUEST_RESPONSE",
                    "deprecated": false,
                    "valid": true,
                },
                {
                    "op": "acme.orders.v1.Orders/Watch",
                    "pattern": "REQUEST_STREAM",
                    "deprecated": true,
                    "valid": false,
                },
            ],
        })
    );
    assert_eq!(queries.received(), vec![PACKAGE.parse().unwrap()]);
}

#[tokio::test]
async fn a_contract_nobody_pushed_is_not_found() {
    let (app, _queries) = detail(|| Ok(None));

    let (status, body) = get_json(app, DETAIL_PATH, &viewer_token()).await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["detail"], "no contract has this package");
}

#[tokio::test]
async fn a_package_that_is_not_one_is_not_found_and_nothing_is_read() {
    let (app, queries) = detail(|| Ok(None));

    let (status, body) =
        get_json(app, "/api/v1/contracts/Not%20A%20Package", &viewer_token()).await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["detail"], "no contract has this package");
    assert_eq!(queries.received(), Vec::new());
}

#[tokio::test]
async fn a_token_that_grants_no_role_reads_nothing() {
    let (app, queries) = listing(|| Ok(nothing()));
    let (status, _body) = get_json(app, PATH, &roleless_token()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(queries.received(), Vec::new());

    let (app, queries) = detail(|| Ok(None));
    let (status, _body) = get_json(app, DETAIL_PATH, &roleless_token()).await;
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
            ReadError::Internal("the contracts could not be read".to_owned()),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    ] {
        let detail_text = error.to_string();
        let listed = error.clone();
        let (app, _queries) = listing(move || Err(listed.clone()));
        let (answered, body) = get_json(app, PATH, &viewer_token()).await;
        assert_eq!(answered, status);
        assert_eq!(body["detail"], detail_text);

        let (app, _queries) = detail(move || Err(error.clone()));
        let (answered, body) = get_json(app, DETAIL_PATH, &viewer_token()).await;
        assert_eq!(answered, status);
        assert_eq!(body["detail"], detail_text);
    }
}

#[tokio::test]
async fn the_detail_of_a_contract_carries_the_source_of_its_revision_when_it_has_one() {
    let (app, _queries) = detail(|| {
        Ok(Some(ContractView {
            proto: Some("syntax = \"proto3\";\n\npackage acme.orders.v1;\n".to_owned()),
            ..view()
        }))
    });

    let (status, body) = get_json(app, DETAIL_PATH, &viewer_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["proto"],
        "syntax = \"proto3\";\n\npackage acme.orders.v1;\n"
    );
}

#[tokio::test]
async fn the_detail_of_a_contract_whose_source_is_not_rendered_has_no_proto_member() {
    let (app, _queries) = detail(|| Ok(Some(view())));

    let (_status, body) = get_json(app, DETAIL_PATH, &viewer_token()).await;

    assert!(body.get("proto").is_none(), "{body}");
}

#[tokio::test]
async fn the_list_of_contracts_never_carries_the_source() {
    let (app, _queries) = listing(|| {
        Ok(Paged {
            items: vec![ContractView {
                proto: Some("syntax = \"proto3\";\n".to_owned()),
                ..view()
            }],
            next: None,
        })
    });

    let (_status, body) = get_json(app, PATH, &viewer_token()).await;

    assert!(body["items"][0].get("proto").is_none(), "{body}");
}
