//! Acceptance clause 6 of milestone M5: every outcome and every admission rejection is told to an HTTP caller
//! with the status and the problem+json of the status table of the specification.
//!
//! The rows are read from the specification itself, so a row added to it fails the completeness check until a
//! scenario drives it through a real node or the row says where its status is proven.

use std::collections::BTreeSet;
use std::error::Error;

use ostrel_e2e::raw_client::RawClient;
use ostrel_e2e::wait::{GRACE, read_within};
use ostrel_testkit::forms_contract::Bookings;

use crate::http_support::{
    HoldingResponder, HttpAnswer, JSON, OTHER_CLIENT, OTHER_SECRET, PROTOBUF, Request, SERVED_OPS,
    SYNC_WAIT_NO_DELAY_REACHES, Web, booking_json, client_token, cluster_of_forms, web_url,
};
use crate::support::Test;

const SPECIFICATION: &str = include_str!("../../../../docs/spec/24-edge-http.md");

/// The rows of the status table: the key of each (what it names, and the detail code it is told by), and the
/// text of its status.
fn rows_of_the_table() -> Vec<(String, String)> {
    let table = SPECIFICATION
        .split("## 24.7")
        .nth(1)
        .and_then(|rest| rest.split("Error bodies").next())
        .unwrap_or_default();
    table
        .lines()
        .filter(|line| {
            line.starts_with("| ") && !line.starts_with("| Outcome") && !line.starts_with("|---")
        })
        .filter_map(|line| {
            let mut cells = line.trim_matches('|').split('|').map(str::trim);
            let outcome = cells.next()?;
            let status = cells.next()?;
            let head = outcome.split(" with ").next().unwrap_or(outcome);
            let mut key = backticked(head).join(",");
            if let Some(code) = backticked(outcome)
                .iter()
                .find_map(|token| token.strip_prefix("detailCode: "))
            {
                key = format!("{key}/{code}");
            }
            Some((key, status.to_owned()))
        })
        .collect()
}

fn backticked(text: &str) -> Vec<String> {
    text.split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

/// What a caller of the listener is told of a call that ended or was refused.
#[derive(Debug, PartialEq, Eq)]
struct Told {
    status: u16,
    outcome: String,
    detail_code: String,
}

fn told(answer: &HttpAnswer) -> Result<Told, Box<dyn Error>> {
    let problem = answer.json()?;
    assert_eq!(
        answer.header("content-type"),
        Some("application/problem+json"),
        "{answer:?}"
    );
    assert_eq!(problem["status"], answer.status, "{problem}");
    assert_eq!(
        problem["type"],
        format!(
            "urn:ostrel:outcome:{}",
            problem["outcome"]["code"].as_str().unwrap_or_default()
        )
    );
    let code = problem["outcome"]["code"].as_str().unwrap_or_default();
    let reason = problem["outcome"]["rejectReason"].as_str();
    Ok(Told {
        status: answer.status,
        outcome: reason.map_or_else(|| code.to_owned(), |reason| format!("{code}/{reason}")),
        detail_code: problem["outcome"]["detailCode"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    })
}

fn invoke_url(url: &str, op: &str) -> String {
    format!("{url}/v1/ops/{op}")
}

async fn post(
    url: &str,
    op: &str,
    token: &str,
    content_type: &str,
    accept: Option<&str>,
    body: &str,
) -> Result<HttpAnswer, Box<dyn Error>> {
    let mut request = Request::post(&invoke_url(url, op)).bearer(token);
    if let Some(accept) = accept {
        request = request.header("accept", accept);
    }
    request
        .body(content_type, body.as_bytes().to_vec())
        .send()
        .await
}

/// The rows no scenario here drives through a node, with where each is proven.
const PROVEN_BY_THE_EDGE_TESTS: [&str; 7] = [
    "THROTTLED",
    "OVERLOADED",
    "UNAVAILABLE",
    "DEADLINE_EXCEEDED",
    "RESULT_EXPIRED",
    "INCOMPLETE",
    "INTERNAL",
];

/// Rows whose outcome no call made over HTTP produces, or that no HTTP caller reads through a status.
const NO_STATUS_TO_DRIVE: [&str; 2] = [
    "REJECTED/INCOMPATIBLE_CONTRACT,REJECTED/SDK_UNSUPPORTED",
    "REJECTED/POLICY_INVALID",
];

/// The mutation that fails it: a row of the status table is added, removed or renamed in the specification and
/// no scenario or note of this file follows it.
#[test]
fn every_row_of_the_status_table_is_driven_by_a_scenario_or_says_where_it_is_proven() {
    let rows = rows_of_the_table();
    let keys: BTreeSet<_> = rows.iter().map(|(key, _status)| key.as_str()).collect();
    let driven: BTreeSet<_> = DRIVEN.iter().copied().collect();
    let elsewhere: BTreeSet<_> = PROVEN_BY_THE_EDGE_TESTS
        .into_iter()
        .chain(NO_STATUS_TO_DRIVE)
        .chain(["STREAM_INTERRUPTED"])
        .collect();

    assert_eq!(
        keys,
        driven.union(&elsewhere).copied().collect::<BTreeSet<_>>(),
        "a row of the table has no scenario, or a scenario no row"
    );
    let interrupted = rows
        .iter()
        .find(|(key, _status)| key == "STREAM_INTERRUPTED")
        .map(|(_key, status)| status.as_str());
    assert!(
        interrupted.is_some_and(|status| status.starts_with("none")),
        "STREAM_INTERRUPTED reaches an HTTP caller only as the final event of an event stream: {interrupted:?}"
    );
}

/// The keys of the table the scenario below drives.
const DRIVEN: [&str; 14] = [
    "OK",
    "APP_ERROR",
    "REJECTED/UNAUTHENTICATED",
    "REJECTED/PERMISSION_DENIED",
    "REJECTED/INVALID_ARGUMENT",
    "REJECTED/NOT_FOUND",
    "REJECTED/PAYLOAD_TOO_LARGE",
    "REJECTED/UNSUPPORTED",
    "REJECTED/UNSUPPORTED/ACCEPT_UNSUPPORTED",
    "REJECTED/UNSUPPORTED/METHOD_NOT_ALLOWED",
    "NO_RESPONDERS",
    "RESPONDER_LOST,RESPONDER_FAILED",
    "IDEMPOTENCY_CONFLICT",
    "CANCELLED",
];

/// The mutation that fails it: one status of the mapping is changed (a rejection told `500`, a content type
/// told `400`), or a refusal is told in a body that is not problem+json.
#[tokio::test(flavor = "multi_thread")]
async fn every_refusal_is_told_with_its_status_and_problem_json_and_a_call_that_ends_with_its_outcome()
-> Test {
    let cluster = cluster_of_forms(
        &Web::of_clients()
            .denying_others()
            .limiting_bodies_to("1KiB"),
    )
    .await?;
    let url = web_url(&cluster)?;
    let token = client_token(&cluster).await?;
    let other = RawClient::connect(&cluster.node(0).data_endpoint(), OTHER_CLIENT, OTHER_SECRET)
        .await?
        .token()
        .to_owned();
    let body = booking_json("b-1");
    let hold = Bookings::HOLD;
    let mut seen: Vec<(&str, Told)> = Vec::new();

    seen.push((
        "REJECTED/UNAUTHENTICATED",
        told(
            &Request::post(&invoke_url(&url, hold))
                .body(JSON, body.clone().into_bytes())
                .send()
                .await?,
        )?,
    ));
    seen.push((
        "REJECTED/PERMISSION_DENIED",
        told(&post(&url, hold, &other, JSON, None, &body).await?)?,
    ));
    seen.push((
        "REJECTED/INVALID_ARGUMENT",
        told(
            &post(
                &url,
                hold,
                &token,
                JSON,
                None,
                r#"{"bookingId":"b","bogus":1}"#,
            )
            .await?,
        )?,
    ));
    seen.push((
        "REJECTED/NOT_FOUND",
        told(
            &post(
                &url,
                "acme.forms.v1.Bookings/Missing",
                &token,
                JSON,
                None,
                &body,
            )
            .await?,
        )?,
    ));
    seen.push((
        "REJECTED/PAYLOAD_TOO_LARGE",
        told(
            &post(
                &url,
                hold,
                &token,
                JSON,
                None,
                &booking_json(&"x".repeat(4096)),
            )
            .await?,
        )?,
    ));
    seen.push((
        "REJECTED/UNSUPPORTED",
        told(&post(&url, hold, &token, "text/plain", None, &body).await?)?,
    ));
    seen.push((
        "REJECTED/UNSUPPORTED",
        told(
            &post(
                &url,
                hold,
                &token,
                "application/json; charset=latin1",
                None,
                &body,
            )
            .await?,
        )?,
    ));
    seen.push((
        "REJECTED/UNSUPPORTED",
        told(&post(&url, "acme.orders.v1.Feed/Sync", &token, JSON, None, "{}").await?)?,
    ));
    seen.push((
        "REJECTED/UNSUPPORTED/ACCEPT_UNSUPPORTED",
        told(&post(&url, hold, &token, JSON, Some("text/html"), &body).await?)?,
    ));
    seen.push((
        "REJECTED/UNSUPPORTED/ACCEPT_UNSUPPORTED",
        told(&post(&url, "acme.orders.v1.Feed/Watch", &token, JSON, None, "{}").await?)?,
    ));
    seen.push((
        "REJECTED/UNSUPPORTED/ACCEPT_UNSUPPORTED",
        told(
            &post(
                &url,
                hold,
                &token,
                PROTOBUF,
                Some("application/json;q=0, text/html"),
                &body,
            )
            .await?,
        )?,
    ));
    seen.push((
        "REJECTED/UNSUPPORTED/METHOD_NOT_ALLOWED",
        told(
            &Request::get(&invoke_url(&url, hold))
                .bearer(&token)
                .send()
                .await?,
        )?,
    ));
    seen.push((
        "NO_RESPONDERS",
        told(&post(&url, hold, &token, JSON, None, &body).await?)?,
    ));

    let expected = [
        (
            "REJECTED/UNAUTHENTICATED",
            401,
            "REJECTED/UNAUTHENTICATED",
            "",
        ),
        (
            "REJECTED/PERMISSION_DENIED",
            403,
            "REJECTED/PERMISSION_DENIED",
            "",
        ),
        (
            "REJECTED/INVALID_ARGUMENT",
            400,
            "REJECTED/INVALID_ARGUMENT",
            "",
        ),
        ("REJECTED/NOT_FOUND", 404, "REJECTED/NOT_FOUND", ""),
        (
            "REJECTED/PAYLOAD_TOO_LARGE",
            413,
            "REJECTED/PAYLOAD_TOO_LARGE",
            "",
        ),
        (
            "REJECTED/UNSUPPORTED",
            415,
            "REJECTED/UNSUPPORTED",
            "CONTENT_TYPE_UNSUPPORTED",
        ),
        (
            "REJECTED/UNSUPPORTED",
            415,
            "REJECTED/UNSUPPORTED",
            "CONTENT_TYPE_UNSUPPORTED",
        ),
        (
            "REJECTED/UNSUPPORTED",
            400,
            "REJECTED/UNSUPPORTED",
            "PATTERN_UNSUPPORTED",
        ),
        (
            "REJECTED/UNSUPPORTED/ACCEPT_UNSUPPORTED",
            406,
            "REJECTED/UNSUPPORTED",
            "ACCEPT_UNSUPPORTED",
        ),
        (
            "REJECTED/UNSUPPORTED/ACCEPT_UNSUPPORTED",
            406,
            "REJECTED/UNSUPPORTED",
            "ACCEPT_UNSUPPORTED",
        ),
        (
            "REJECTED/UNSUPPORTED/ACCEPT_UNSUPPORTED",
            406,
            "REJECTED/UNSUPPORTED",
            "ACCEPT_UNSUPPORTED",
        ),
        (
            "REJECTED/UNSUPPORTED/METHOD_NOT_ALLOWED",
            405,
            "REJECTED/UNSUPPORTED",
            "METHOD_NOT_ALLOWED",
        ),
        ("NO_RESPONDERS", 503, "NO_RESPONDERS", ""),
    ]
    .map(|(key, status, outcome, detail_code)| {
        (
            key,
            Told {
                status,
                outcome: outcome.to_owned(),
                detail_code: detail_code.to_owned(),
            },
        )
    });

    assert_eq!(seen.len(), expected.len());
    let mismatches: Vec<_> = seen
        .iter()
        .zip(&expected)
        .filter(|(seen, expected)| seen != expected)
        .collect();
    assert!(mismatches.is_empty(), "{mismatches:#?}");
    Ok(())
}

/// The mutation that fails it: an outcome of a call that ran is told with another status than its row, or an
/// application error loses its declared message.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_ran_is_told_with_the_status_of_its_outcome_and_a_duplicate_with_another_request_is_409()
-> Test {
    let cluster = cluster_of_forms(&Web::of_clients().waiting(SYNC_WAIT_NO_DELAY_REACHES)).await?;
    let mut responder = HoldingResponder::serving(&cluster, &SERVED_OPS, 8).await?;
    let url = web_url(&cluster)?;
    let token = client_token(&cluster).await?;
    let body = booking_json("b-1");

    let sync = |key: &'static str, content: String| {
        let (url, token) = (url.clone(), token.clone());
        tokio::spawn(async move {
            Request::post(&invoke_url(&url, Bookings::BOOK))
                .bearer(&token)
                .header("idempotency-key", key)
                .body(JSON, content.into_bytes())
                .send()
                .await
                .map_err(|failed| failed.to_string())
        })
    };
    let hold = |content: String| {
        let (url, token) = (url.clone(), token.clone());
        tokio::spawn(async move {
            Request::post(&invoke_url(&url, Bookings::HOLD))
                .bearer(&token)
                .body(JSON, content.into_bytes())
                .send()
                .await
                .map_err(|failed| failed.to_string())
        })
    };

    let ok = sync("ok", body.clone());
    let attempt = responder.invocation().await?;
    responder
        .confirm(attempt.r#ref.as_ref().ok_or("no attempt")?, "b-1", "booked")
        .await?;
    let ok = ok.await??;
    let conflict = sync("ok", booking_json("b-2")).await??;

    let refused = hold(body.clone());
    let attempt = responder.invocation().await?;
    responder
        .refuse(attempt.r#ref.as_ref().ok_or("no attempt")?, "no room")
        .await?;
    let refused = refused.await??;

    let failed = hold(body.clone());
    let attempt = responder.invocation().await?;
    responder
        .fail(attempt.r#ref.as_ref().ok_or("no attempt")?)
        .await?;
    let failed = failed.await??;

    let cancelled = sync("cancel-me", body.clone());
    let attempt = responder.invocation().await?;
    let cancel = Request::post(&format!("{}:cancel", invoke_url(&url, Bookings::BOOK)))
        .bearer(&token)
        .body(
            JSON,
            br#"{"idempotencyKey":"cancel-me","reason":"changed my mind"}"#.to_vec(),
        )
        .send()
        .await?;
    let cancelled = read_within::<_, Box<dyn Error>>(
        "the call that was cancelled being answered",
        GRACE,
        async { Ok(cancelled.await??) },
    )
    .await?;

    assert_eq!(cancel.status, 200, "{cancel:?}");
    assert_eq!(
        told(&cancelled)?,
        Told {
            status: 409,
            outcome: "CANCELLED".to_owned(),
            detail_code: String::new()
        }
    );
    assert_eq!(attempt.op, Bookings::BOOK);
    assert_eq!(
        (ok.status, ok.json()?),
        (
            200,
            serde_json::json!({"bookingId": "b-1", "note": "booked"})
        )
    );
    assert_eq!(
        told(&conflict)?,
        Told {
            status: 409,
            outcome: "IDEMPOTENCY_CONFLICT".to_owned(),
            detail_code: String::new()
        }
    );
    assert_eq!(
        told(&refused)?,
        Told {
            status: 422,
            outcome: "APP_ERROR".to_owned(),
            detail_code: String::new()
        }
    );
    assert_eq!(
        refused.json()?["appError"]["message"],
        "no room",
        "{refused:?}"
    );
    assert_eq!(
        told(&failed)?,
        Told {
            status: 502,
            outcome: "RESPONDER_FAILED".to_owned(),
            detail_code: String::new()
        }
    );
    Ok(())
}
