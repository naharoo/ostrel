//! Acceptance clause 6 of milestone M5: every outcome and every admission rejection is told to an HTTP caller
//! with the status and the problem+json of the status table of the specification.
//!
//! The rows are read from the specification itself, so a row added to it fails the completeness check until a
//! scenario drives it through a real node or the row says where its status is proven.

use std::collections::BTreeSet;
use std::error::Error;

use ostrel_contract_fixtures::forms_contract::Bookings;
use ostrel_e2e::raw_client::RawClient;
use ostrel_e2e::wait::{GRACE, read_within};

use crate::http_support::{
    HoldingResponder, HttpAnswer, JSON, OTHER_CLIENT, OTHER_SECRET, PROTOBUF, Request, SERVED_OPS,
    SYNC_WAIT_NO_DELAY_REACHES, Web, at, booking_json, client_token, cluster_of_forms, web_url,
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
    assert_eq!(at(&problem, "/status"), answer.status, "{problem}");
    assert_eq!(
        at(&problem, "/type").as_str().unwrap_or_default(),
        format!(
            "urn:ostrel:outcome:{}",
            at(&problem, "/outcome/code").as_str().unwrap_or_default()
        )
    );
    let code = at(&problem, "/outcome/code").as_str().unwrap_or_default();
    let reason = at(&problem, "/outcome/rejectReason").as_str();
    Ok(Told {
        status: answer.status,
        outcome: reason.map_or_else(|| code.to_owned(), |reason| format!("{code}/{reason}")),
        detail_code: at(&problem, "/outcome/detailCode")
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

type Refusal = (&'static str, Told);

fn refusal(key: &'static str, status: u16, outcome: &str, detail_code: &str) -> Refusal {
    (
        key,
        Told {
            status,
            outcome: outcome.to_owned(),
            detail_code: detail_code.to_owned(),
        },
    )
}

/// What the listener must tell of each request `refusals_told` makes, in the order it makes them.
fn refusals_expected() -> Vec<Refusal> {
    let unsupported = "REJECTED/UNSUPPORTED";
    let not_acceptable = "REJECTED/UNSUPPORTED/ACCEPT_UNSUPPORTED";
    vec![
        refusal(
            "REJECTED/UNAUTHENTICATED",
            401,
            "REJECTED/UNAUTHENTICATED",
            "",
        ),
        refusal(
            "REJECTED/PERMISSION_DENIED",
            403,
            "REJECTED/PERMISSION_DENIED",
            "",
        ),
        refusal(
            "REJECTED/INVALID_ARGUMENT",
            400,
            "REJECTED/INVALID_ARGUMENT",
            "",
        ),
        refusal("REJECTED/NOT_FOUND", 404, "REJECTED/NOT_FOUND", ""),
        refusal(
            "REJECTED/PAYLOAD_TOO_LARGE",
            413,
            "REJECTED/PAYLOAD_TOO_LARGE",
            "",
        ),
        refusal(unsupported, 415, unsupported, "CONTENT_TYPE_UNSUPPORTED"),
        refusal(unsupported, 415, unsupported, "CONTENT_TYPE_UNSUPPORTED"),
        refusal(unsupported, 400, unsupported, "PATTERN_UNSUPPORTED"),
        refusal(not_acceptable, 406, unsupported, "ACCEPT_UNSUPPORTED"),
        refusal(not_acceptable, 406, unsupported, "ACCEPT_UNSUPPORTED"),
        refusal(not_acceptable, 406, unsupported, "ACCEPT_UNSUPPORTED"),
        refusal(
            "REJECTED/UNSUPPORTED/METHOD_NOT_ALLOWED",
            405,
            unsupported,
            "METHOD_NOT_ALLOWED",
        ),
        refusal("NO_RESPONDERS", 503, "NO_RESPONDERS", ""),
    ]
}

/// The requests the listener refuses or ends at once, each with the key of the row of the table it drives.
async fn refusals_told(
    url: &str,
    token: &str,
    other: &str,
) -> Result<Vec<Refusal>, Box<dyn Error>> {
    let body = booking_json("b-1");
    let hold = Bookings::HOLD;
    let missing = "acme.forms.v1.Bookings/Missing";
    let sync_op = "acme.orders.v1.Feed/Sync";
    let watch_op = "acme.orders.v1.Feed/Watch";
    let too_large = booking_json(&"x".repeat(4096));
    let anonymous = Request::post(&invoke_url(url, hold))
        .body(JSON, body.clone().into_bytes())
        .send()
        .await?;
    let by_get = Request::get(&invoke_url(url, hold))
        .bearer(token)
        .send()
        .await?;
    let latin1 = "application/json; charset=latin1";
    let unmet = "application/json;q=0, text/html";
    let answers = [
        ("REJECTED/UNAUTHENTICATED", anonymous),
        (
            "REJECTED/PERMISSION_DENIED",
            post(url, hold, other, JSON, None, &body).await?,
        ),
        (
            "REJECTED/INVALID_ARGUMENT",
            post(
                url,
                hold,
                token,
                JSON,
                None,
                r#"{"bookingId":"b","bogus":1}"#,
            )
            .await?,
        ),
        (
            "REJECTED/NOT_FOUND",
            post(url, missing, token, JSON, None, &body).await?,
        ),
        (
            "REJECTED/PAYLOAD_TOO_LARGE",
            post(url, hold, token, JSON, None, &too_large).await?,
        ),
        (
            "REJECTED/UNSUPPORTED",
            post(url, hold, token, "text/plain", None, &body).await?,
        ),
        (
            "REJECTED/UNSUPPORTED",
            post(url, hold, token, latin1, None, &body).await?,
        ),
        (
            "REJECTED/UNSUPPORTED",
            post(url, sync_op, token, JSON, None, "{}").await?,
        ),
        (
            "REJECTED/UNSUPPORTED/ACCEPT_UNSUPPORTED",
            post(url, hold, token, JSON, Some("text/html"), &body).await?,
        ),
        (
            "REJECTED/UNSUPPORTED/ACCEPT_UNSUPPORTED",
            post(url, watch_op, token, JSON, None, "{}").await?,
        ),
        (
            "REJECTED/UNSUPPORTED/ACCEPT_UNSUPPORTED",
            post(url, hold, token, PROTOBUF, Some(unmet), &body).await?,
        ),
        ("REJECTED/UNSUPPORTED/METHOD_NOT_ALLOWED", by_get),
        (
            "NO_RESPONDERS",
            post(url, hold, token, JSON, None, &body).await?,
        ),
    ];
    answers
        .into_iter()
        .map(|(key, answer)| Ok((key, told(&answer)?)))
        .collect()
}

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
    let other = RawClient::connect(&cluster.node(0).data_endpoint(), OTHER_CLIENT, OTHER_SECRET)
        .await?
        .token()
        .to_owned();

    let seen = refusals_told(&web_url(&cluster)?, &client_token(&cluster).await?, &other).await?;

    let expected = refusals_expected();
    assert_eq!(seen.len(), expected.len());
    let mismatches: Vec<_> = seen
        .iter()
        .zip(&expected)
        .filter(|(seen, expected)| seen != expected)
        .collect();
    assert!(mismatches.is_empty(), "{mismatches:#?}");
    Ok(())
}

type Pending = tokio::task::JoinHandle<Result<HttpAnswer, String>>;

/// A request of `op` that waits for the call to end, with `key` where the op takes one.
fn waiting_on(
    url: &str,
    token: &str,
    op: &'static str,
    key: Option<&'static str>,
    body: String,
) -> Pending {
    let (url, token) = (url.to_owned(), token.to_owned());
    tokio::spawn(async move {
        let mut request = Request::post(&invoke_url(&url, op)).bearer(&token);
        if let Some(key) = key {
            request = request.header("idempotency-key", key);
        }
        request
            .body(JSON, body.into_bytes())
            .send()
            .await
            .map_err(|failed| failed.to_string())
    })
}

fn told_as(status: u16, outcome: &str) -> Told {
    Told {
        status,
        outcome: outcome.to_owned(),
        detail_code: String::new(),
    }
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
    let book = |key, content: &str| {
        waiting_on(&url, &token, Bookings::BOOK, Some(key), content.to_owned())
    };
    let hold = || waiting_on(&url, &token, Bookings::HOLD, None, body.clone());

    let ok = book("ok", &body);
    let attempt = responder.invocation().await?;
    responder
        .confirm(attempt.r#ref.as_ref().ok_or("no attempt")?, "b-1", "booked")
        .await?;
    let ok = ok.await??;
    let conflict = book("ok", &booking_json("b-2")).await??;

    let cancelled = book("cancel-me", &body);
    responder.invocation().await?;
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

    let refused = hold();
    let attempt = responder.invocation().await?;
    responder
        .refuse(attempt.r#ref.as_ref().ok_or("no attempt")?, "no room")
        .await?;
    let refused = refused.await??;

    let failed = hold();
    let attempt = responder.invocation().await?;
    responder
        .fail(attempt.r#ref.as_ref().ok_or("no attempt")?)
        .await?;
    let failed = failed.await??;

    assert_eq!(
        (ok.status, ok.json()?),
        (
            200,
            serde_json::json!({"bookingId": "b-1", "note": "booked"})
        )
    );
    assert_eq!(told(&conflict)?, told_as(409, "IDEMPOTENCY_CONFLICT"));
    assert_eq!(cancel.status, 200, "{cancel:?}");
    assert_eq!(told(&cancelled)?, told_as(409, "CANCELLED"));
    assert_eq!(told(&refused)?, told_as(422, "APP_ERROR"));
    assert_eq!(
        at(&refused.json()?, "/appError/message"),
        "no room",
        "{refused:?}"
    );
    assert_eq!(told(&failed)?, told_as(502, "RESPONDER_FAILED"));
    Ok(())
}
