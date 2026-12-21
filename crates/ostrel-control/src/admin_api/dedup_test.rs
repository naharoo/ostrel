use axum::http::StatusCode;
use ostrel_core::call_listing::{DedupRecord, DedupRecordState};
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_values::Ts;
use serde_json::json;

use super::*;
use crate::admin_api::test_support::{
    Queries, admin_token, app_over, get_json, get_text, operator_token, scripted_read,
    unreachable_reads, viewer_token,
};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";
const CREATE: &str = "acme.orders.v1.Orders/Create";
const PATH: &str = "/api/v1/dedup";
const FULL: &str = "/api/v1/dedup?op=acme.orders.v1.Orders/Create&scope=acme&key=order-17";
const PLANTED_HASH: [u8; 32] = [0xab; 32];

type DedupQuery = (OpId, String, String);

pub(crate) fn record(state: DedupRecordState, expires_at: Option<i64>) -> DedupRecord {
    DedupRecord {
        call_id: CALL.parse::<CallId>().unwrap(),
        request_hash: PLANTED_HASH,
        state,
        admitted_at: Ts::try_from(1_800_000_000_000_000).unwrap(),
        expires_at: expires_at.map(|micros| Ts::try_from(micros).unwrap()),
    }
}

fn lookup(
    answer: impl Fn() -> Result<Option<DedupRecord>, ReadError> + Send + Sync + 'static,
) -> (Router, Queries<DedupQuery>) {
    let (dedup, queries) = scripted_read(answer);
    (
        app_over(AdminReads {
            dedup,
            ..unreachable_reads()
        }),
        queries,
    )
}

#[tokio::test]
async fn the_op_scope_and_key_reach_the_read() {
    let (app, queries) = lookup(|| Ok(None));

    let (_status, _body) = get_json(app, FULL, &operator_token()).await;

    assert_eq!(
        queries.received(),
        vec![(
            CREATE.parse::<OpId>().unwrap(),
            "acme".to_owned(),
            "order-17".to_owned()
        )]
    );
}

#[tokio::test]
async fn a_missing_empty_or_invalid_parameter_is_refused_and_nothing_is_read() {
    for (query, detail) in [
        ("scope=acme&key=k", "the query needs `op`"),
        (
            "op=acme.orders.v1.Orders/Create&key=k",
            "the query needs `scope`",
        ),
        (
            "op=acme.orders.v1.Orders/Create&scope=acme",
            "the query needs `key`",
        ),
        ("", "the query needs `op`"),
        (
            "op=acme.orders.v1.Orders/Create&scope=&key=k",
            "the query's `scope` is empty",
        ),
        (
            "op=acme.orders.v1.Orders/Create&scope=acme&key=",
            "the query's `key` is empty",
        ),
        ("op=nope&scope=acme&key=k", "the `op` is not an op id: "),
        (
            "op=acme.orders.v1.Orders/Create&scope=a&key=k&limit=3",
            "the query has an unknown parameter `limit`",
        ),
    ] {
        let (app, queries) = lookup(|| Ok(None));

        let (status, body) = get_json(app, &format!("{PATH}?{query}"), &operator_token()).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        assert!(
            body["detail"].as_str().unwrap().starts_with(detail),
            "{query}: {body}"
        );
        assert_eq!(queries.received(), Vec::new(), "{query}");
    }
}

#[tokio::test]
async fn no_record_is_not_found() {
    let (app, _queries) = lookup(|| Ok(None));

    let (status, body) = get_json(app, FULL, &operator_token()).await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["detail"], "no dedup record has this op, scope and key");
}

#[tokio::test]
async fn an_in_flight_record_is_its_call_and_admission_time() {
    let (app, _queries) = lookup(|| Ok(Some(record(DedupRecordState::InFlight, None))));

    let (status, body) = get_json(app, FULL, &operator_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({
            "callId": CALL,
            "state": "IN_FLIGHT",
            "admittedAtUnixUs": 1_800_000_000_000_000_i64,
        })
    );
}

#[tokio::test]
async fn a_completed_record_says_whether_its_result_is_cached_and_when_it_expires() {
    for cached in [true, false] {
        let (app, _queries) = lookup(move || {
            Ok(Some(record(
                DedupRecordState::Completed { cached },
                Some(1_800_000_600_000_000),
            )))
        });

        let (status, body) = get_json(app, FULL, &admin_token()).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            json!({
                "callId": CALL,
                "state": "COMPLETED",
                "cached": cached,
                "admittedAtUnixUs": 1_800_000_000_000_000_i64,
                "expiresAtUnixUs": 1_800_000_600_000_000_i64,
            })
        );
    }
}

#[tokio::test]
async fn the_request_hash_of_a_record_is_found_nowhere_in_the_answer() {
    let (app, _queries) = lookup(|| {
        Ok(Some(record(
            DedupRecordState::Completed { cached: true },
            Some(1_800_000_600_000_000),
        )))
    });

    let (_status, text) = get_text(app, FULL, &operator_token()).await;

    assert!(text.contains(CALL), "{text}");
    assert!(!text.contains(&"ab".repeat(32)), "{text}");
    assert!(!text.contains("171"), "{text}");
    assert!(!text.contains("hash"), "{text}");
}

#[tokio::test]
async fn a_viewer_may_not_look_a_record_up_and_nothing_is_read() {
    let (app, queries) = lookup(|| Ok(None));

    let (status, _body) = get_json(app, FULL, &viewer_token()).await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(queries.received(), Vec::new());
}

#[tokio::test]
async fn a_read_that_failed_is_answered_as_it_failed() {
    for (error, status) in [
        (
            ReadError::Unavailable("the Backend did not answer".to_owned()),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            ReadError::Internal("the dedup record could not be read".to_owned()),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    ] {
        let detail = error.to_string();
        let (app, _queries) = lookup(move || Err(error.clone()));

        let (answered, body) = get_json(app, FULL, &operator_token()).await;

        assert_eq!(answered, status);
        assert_eq!(body["detail"], detail);
    }
}
