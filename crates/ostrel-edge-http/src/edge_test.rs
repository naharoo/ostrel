use axum::http::{Method, StatusCode};
use ostrel_core::admission::PayloadForm;
use ostrel_core::admission::caller_options::CallOptions;
use ostrel_core::admission::rejection::{AdmissionError, Rejection};
use ostrel_core::auth_failures::AuthFailureReason;
use ostrel_core::capabilities::{Party, StreamsCapability, StreamsNotListed};
use ostrel_core::quotas::definition::QuotaTerms;
use ostrel_proto::ostrel::gateway::v1::{ExchangePattern, TraceContext};
use serde_json::json;

use crate::http_calls_support::{Gate, answer_of};
use crate::negotiation::ResponseForm;
use crate::route::Route;
use crate::test_support::{
    BODY_READ_TIMEOUT, MAX_BODY, Node, SITE, access_token, header, json_of, request, send,
    stalled_after, streamed,
};

const CREATE: &str = "/v1/ops/acme.orders.v1.Orders/Create";

async fn bearer() -> String {
    format!("Bearer {}", access_token().await)
}

/// A call from the Client of the fixtures, on a listener that requires client auth.
async fn call(
    node: &Node,
    headers: &[(&str, &str)],
    body: &[u8],
) -> axum::http::Response<axum::body::Body> {
    call_with(&access_token().await, node, headers, body).await
}

/// The same call with a token the test holds, for a test that compares what the admission was handed with it.
async fn call_with(
    token: &str,
    node: &Node,
    headers: &[(&str, &str)],
    body: &[u8],
) -> axum::http::Response<axum::body::Body> {
    let token = format!("Bearer {token}");
    let mut all = vec![("authorization", token.as_str())];
    all.extend_from_slice(headers);
    send(
        &node.router(true, false),
        request(Method::POST, CREATE, &all, body),
    )
    .await
}

#[tokio::test]
async fn a_request_with_no_token_is_unauthorized_whatever_its_content_type() {
    for content_type in ["text/plain", "application/xml", "application/json"] {
        let node = Node::default();

        let response = send(
            &node.router(true, false),
            request(
                Method::POST,
                CREATE,
                &[("content-type", content_type), ("accept", "text/html")],
                b"{}",
            ),
        )
        .await;

        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{content_type}"
        );
        assert_eq!(
            header(&response, "www-authenticate").as_deref(),
            Some("Bearer")
        );
        assert_eq!(node.asked().admitted.len(), 0);
    }
}

#[tokio::test]
async fn a_public_listener_refuses_a_request_with_no_user_token_before_its_content_type() {
    let node = Node::default();

    let response = send(
        &node.router(false, false),
        request(
            Method::POST,
            CREATE,
            &[("content-type", "text/plain")],
            b"{}",
        ),
    )
    .await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(node.asked().admitted.len(), 0);
}

#[tokio::test]
async fn a_token_that_is_not_valid_is_unauthorized_before_the_content_type_is_read() {
    let node = Node::default();

    let response = send(
        &node.router(true, false),
        request(
            Method::POST,
            CREATE,
            &[
                ("authorization", "Bearer not.a.token"),
                ("content-type", "text/plain"),
            ],
            b"{}",
        ),
    )
    .await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        json_of(response).await["detail"],
        json!("the client access token is not valid")
    );
    assert_eq!(node.asked().admitted.len(), 0);
}

#[tokio::test]
async fn the_two_bearer_refusals_say_header_where_grpc_says_metadata() {
    for (credential, detail) in [
        (
            "Basic abc",
            "the authorization header carries no bearer token",
        ),
        ("Bearer", "the authorization header carries no bearer token"),
    ] {
        let node = Node::default();

        let response = send(
            &node.router(true, false),
            request(
                Method::POST,
                CREATE,
                &[("authorization", credential)],
                b"{}",
            ),
        )
        .await;

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{credential}");
        assert_eq!(json_of(response).await["detail"], json!(detail));
    }
    let node = Node::default();
    let mut not_text = request(Method::POST, CREATE, &[], b"{}");
    not_text.headers_mut().insert(
        "authorization",
        axum::http::HeaderValue::from_bytes(&[0xff]).unwrap(),
    );

    let response = send(&node.router(true, false), not_text).await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        json_of(response).await["detail"],
        json!("the authorization header is not text")
    );
}

#[tokio::test]
async fn an_unsupported_content_type_is_415_and_a_charset_other_than_utf_8_is_too() {
    for content_type in ["text/plain", "application/json; charset=iso-8859-1"] {
        let node = Node::default();

        let response = call(&node, &[("content-type", content_type)], b"{}").await;

        assert_eq!(
            response.status(),
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "{content_type}"
        );
        let document = json_of(response).await;
        assert_eq!(
            document["outcome"]["detailCode"],
            json!("CONTENT_TYPE_UNSUPPORTED")
        );
        assert_eq!(node.asked().admitted.len(), 0);
    }
}

#[tokio::test]
async fn an_accept_that_cannot_be_met_is_406() {
    let node = Node::default();

    let response = call(&node, &[("accept", "text/html")], b"{}").await;

    assert_eq!(response.status(), StatusCode::NOT_ACCEPTABLE);
    assert_eq!(
        json_of(response).await["outcome"]["detailCode"],
        json!("ACCEPT_UNSUPPORTED")
    );
    assert_eq!(node.asked().admitted.len(), 0);
}

#[tokio::test]
async fn a_streaming_op_called_without_an_event_stream_accept_is_406_by_the_admissions_own_refusal()
{
    let refused = AdmissionError::Rejected(Rejection::StreamsNotListed(StreamsNotListed {
        party: Party::Caller,
        exchange_pattern: ExchangePattern::RequestStream,
    }));
    let node = Node::default().programmed(Err(refused));

    let response = call(&node, &[("accept", "application/json")], b"{}").await;

    assert_eq!(response.status(), StatusCode::NOT_ACCEPTABLE);
    let document = json_of(response).await;
    assert_eq!(
        document["outcome"]["detailCode"],
        json!("ACCEPT_UNSUPPORTED")
    );
    assert_eq!(
        document["detail"],
        json!("the op streams its result: ask for text/event-stream")
    );
    assert_eq!(
        node.asked().admitted[0].streams,
        StreamsCapability::NotListed
    );
}

#[tokio::test]
async fn asking_for_an_event_stream_lists_the_streams_capability() {
    let node = Node::default();

    let response = call(&node, &[("accept", "text/event-stream")], b"{}").await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(node.asked().admitted[0].streams, StreamsCapability::Listed);
    assert_eq!(
        node.asked().responded[0].response_form,
        ResponseForm::EventStream
    );
}

#[tokio::test]
async fn the_request_the_admission_gets_carries_the_headers_and_the_body_as_sent() {
    let node = Node::default();
    let token = access_token().await;

    let response = call_with(
        &token,
        &node,
        &[
            ("content-type", "application/json; charset=utf-8"),
            ("ostrel-timeout", "5s"),
            ("ostrel-max-attempts", "2"),
            ("idempotency-key", "k-1"),
            ("x-acme-region", "eu"),
            ("x-unrelated", "dropped"),
            (
                "traceparent",
                "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
            ),
        ],
        br#"{"sku":"A-1"}"#,
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    let asked = node.asked();
    let admitted = &asked.admitted[0];
    assert_eq!(admitted.op, "acme.orders.v1.Orders/Create");
    assert_eq!(admitted.listener.name, "public");
    assert_eq!(admitted.client_token.as_deref(), Some(token.as_str()));
    assert_eq!(admitted.user_token, None);
    assert_eq!(admitted.payload.as_deref(), Some(&br#"{"sku":"A-1"}"#[..]));
    assert_eq!(admitted.payload_form, PayloadForm::Json);
    assert_eq!(admitted.type_name, None);
    assert_eq!(
        admitted.metadata,
        [("x-acme-region".to_owned(), "eu".to_owned())].into()
    );
    assert_eq!(
        admitted.options,
        CallOptions {
            timeout: Some(prost_types::Duration {
                seconds: 5,
                nanos: 0
            }),
            max_attempts: Some(2),
            idempotency_key: Some("k-1".to_owned()),
            ..CallOptions::default()
        }
    );
    assert_eq!(
        admitted.trace,
        TraceContext {
            traceparent: "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01".to_owned(),
            ..TraceContext::default()
        }
    );
    assert_eq!(admitted.streams, StreamsCapability::NotListed);
    assert_eq!(asked.responded[0].response_form, ResponseForm::Json);
}

#[tokio::test]
async fn a_missing_content_type_is_json_and_a_protobuf_one_is_protobuf_answered_in_protobuf() {
    let node = Node::default();
    call(&node, &[], b"{}").await;
    call(
        &node,
        &[("content-type", "application/x-protobuf")],
        &[0x0a, 0x01, 0x41],
    )
    .await;

    let asked = node.asked();
    assert_eq!(asked.admitted[0].payload_form, PayloadForm::Json);
    assert_eq!(asked.responded[0].response_form, ResponseForm::Json);
    assert_eq!(asked.admitted[1].payload_form, PayloadForm::Protobuf);
    assert_eq!(
        asked.admitted[1].payload.as_deref(),
        Some(&[0x0a, 0x01, 0x41][..])
    );
    assert_eq!(asked.responded[1].response_form, ResponseForm::Protobuf);
}

#[tokio::test]
async fn an_option_header_that_is_not_valid_is_400_and_nothing_is_admitted() {
    for (name, value) in [
        ("ostrel-timeout", "5"),
        ("ostrel-max-attempts", "many"),
        ("ostrel-on-behalf-of", "token"),
    ] {
        let node = Node::default();

        let response = call(&node, &[(name, value)], b"{}").await;

        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{name}");
        assert_eq!(node.asked().admitted.len(), 0);
    }
}

const RESOURCE_ROUTES: [(Method, &str); 4] = [
    (Method::GET, "/v1/calls/c_1"),
    (Method::GET, "/v1/calls/c_1/events"),
    (Method::POST, "/v1/calls/c_1:cancel"),
    (Method::POST, "/v1/ops/acme.orders.v1.Orders/Create:cancel"),
];

#[tokio::test]
async fn an_on_behalf_of_that_is_not_one_bearer_token_is_400_on_every_route_of_a_client_auth_listener()
 {
    let bearer = bearer().await;
    for (label, headers) in [
        ("malformed", vec![("ostrel-on-behalf-of", "token")]),
        (
            "doubled",
            vec![
                ("ostrel-on-behalf-of", "Bearer a"),
                ("ostrel-on-behalf-of", "Bearer b"),
            ],
        ),
    ] {
        let mut routes = RESOURCE_ROUTES.to_vec();
        routes.push((Method::POST, CREATE));
        for (method, path) in routes {
            let node = Node::default();
            let mut all = vec![("authorization", bearer.as_str())];
            all.extend_from_slice(&headers);

            let response = send(
                &node.router(true, false),
                request(method, path, &all, b"{}"),
            )
            .await;

            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{label} {path}");
            let asked = node.asked();
            assert_eq!(asked.resources.len(), 0, "{label} {path}");
            assert_eq!(asked.admitted.len(), 0, "{label} {path}");
        }
    }
}

#[tokio::test]
async fn a_cancel_by_key_with_a_mangled_user_token_does_not_act_in_the_scope_of_the_client_alone() {
    let node = Node::default();

    let response = call_with(
        &access_token().await,
        &node,
        &[("ostrel-on-behalf-of", "Bearer")],
        b"{}",
    )
    .await;
    let cancel = send(
        &node.router(true, false),
        request(
            Method::POST,
            "/v1/ops/acme.orders.v1.Orders/Create:cancel",
            &[
                ("authorization", &bearer().await),
                ("ostrel-on-behalf-of", "Bearer"),
            ],
            b"{}",
        ),
    )
    .await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(cancel.status(), StatusCode::BAD_REQUEST);
    assert_eq!(node.asked().resources.len(), 0);
}

#[tokio::test]
async fn a_public_listener_does_not_read_on_behalf_of_whatever_it_holds() {
    for headers in [
        vec![("ostrel-on-behalf-of", "token")],
        vec![
            ("ostrel-on-behalf-of", "Bearer a"),
            ("ostrel-on-behalf-of", "Bearer b"),
        ],
    ] {
        let node = Node::default();
        let token = bearer().await;
        let mut all = vec![("authorization", token.as_str())];
        all.extend_from_slice(&headers);

        let response = send(
            &node.router(false, false),
            request(Method::POST, CREATE, &all, b"{}"),
        )
        .await;

        assert_eq!(response.status(), StatusCode::OK, "{headers:?}");
        assert_eq!(node.asked().admitted.len(), 1);
    }
}

#[tokio::test]
async fn an_authorization_sent_twice_is_400_on_both_kinds_of_listener_and_on_every_route() {
    let first = bearer().await;
    let second = bearer().await;
    for require_client_auth in [true, false] {
        let mut routes = RESOURCE_ROUTES.to_vec();
        routes.push((Method::POST, CREATE));
        for (method, path) in routes {
            let node = Node::default();

            let response = send(
                &node.router(require_client_auth, false),
                request(
                    method,
                    path,
                    &[("authorization", &first), ("authorization", &second)],
                    b"{}",
                ),
            )
            .await;

            assert_eq!(
                response.status(),
                StatusCode::BAD_REQUEST,
                "{require_client_auth} {path}"
            );
            let asked = node.asked();
            assert_eq!(asked.admitted.len() + asked.resources.len(), 0);
        }
    }
}

#[tokio::test]
async fn a_content_type_sent_twice_is_400_and_nothing_is_admitted() {
    let node = Node::default();

    let response = call(
        &node,
        &[
            ("content-type", "application/json"),
            ("content-type", "application/x-protobuf"),
        ],
        b"{}",
    )
    .await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(node.asked().admitted.len(), 0);
}

#[tokio::test]
async fn a_public_listener_refuses_a_credential_that_is_not_a_bearer_token_as_the_header_says() {
    for credential in ["Basic abc", "Bearer"] {
        let node = Node::default();

        let response = send(
            &node.router(false, false),
            request(
                Method::POST,
                CREATE,
                &[("authorization", credential)],
                b"{}",
            ),
        )
        .await;

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{credential}");
        assert_eq!(
            json_of(response).await["detail"],
            json!("the authorization header carries no bearer token"),
            "{credential}"
        );
        assert_eq!(node.asked().admitted.len(), 0);
    }
}

#[tokio::test]
async fn the_status_of_every_problem_the_edge_answers_is_the_status_of_its_response() {
    let node = Node::default().programmed(Err(AdmissionError::Unavailable));
    let router = node.router(true, false);
    let bearer = bearer().await;
    let refused: Vec<axum::http::Response<axum::body::Body>> = vec![
        send(&router, request(Method::POST, "/v2/ops/x", &[], b"")).await,
        send(&router, request(Method::GET, CREATE, &[], b"")).await,
        send(&router, request(Method::POST, CREATE, &[], b"{}")).await,
        send(
            &router,
            request(
                Method::POST,
                CREATE,
                &[("authorization", &bearer), ("authorization", &bearer)],
                b"{}",
            ),
        )
        .await,
        send(
            &router,
            request(
                Method::POST,
                CREATE,
                &[("authorization", &bearer), ("content-type", "text/plain")],
                b"{}",
            ),
        )
        .await,
        send(
            &router,
            request(
                Method::POST,
                CREATE,
                &[("authorization", &bearer), ("accept", "text/html")],
                b"{}",
            ),
        )
        .await,
        send(
            &router,
            request(
                Method::POST,
                CREATE,
                &[("authorization", &bearer), ("ostrel-timeout", "5")],
                b"{}",
            ),
        )
        .await,
        send(
            &router,
            request(
                Method::POST,
                CREATE,
                &[("authorization", &bearer)],
                &[b' '; MAX_BODY + 1],
            ),
        )
        .await,
        send(
            &router,
            request(Method::POST, CREATE, &[("authorization", &bearer)], b"{}"),
        )
        .await,
    ];
    let mut statuses = Vec::new();
    for response in refused {
        let status = response.status();
        let document = json_of(response).await;
        assert_eq!(document["status"], json!(status.as_u16()), "{document}");
        statuses.push(status.as_u16());
    }

    assert_eq!(statuses, [404, 405, 401, 400, 415, 406, 400, 413, 503]);
}

#[tokio::test]
async fn a_body_at_the_limit_is_admitted_and_one_byte_over_is_413() {
    let node = Node::default();
    let at_limit = vec![b' '; MAX_BODY];
    let over = vec![b' '; MAX_BODY + 1];

    let admitted = call(&node, &[], &at_limit).await;
    let refused = call(&node, &[], &over).await;

    assert_eq!(admitted.status(), StatusCode::OK);
    assert_eq!(refused.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(node.asked().admitted.len(), 1);
}

fn connection_lost() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::ConnectionReset, "connection reset")
}

#[tokio::test]
async fn a_body_the_connection_dropped_is_400_saying_it_could_not_be_read_on_every_route_that_reads_one()
 {
    let node = Node::default();
    let token = bearer().await;
    let router = node.router(true, false);
    for path in [CREATE, "/v1/calls/c_1:cancel"] {
        let response = send(
            &router,
            streamed(
                path,
                &[("authorization", &token)],
                vec![Ok(b"{\"sku\":".as_slice()), Err(connection_lost())],
            ),
        )
        .await;

        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path}");
        let document = json_of(response).await;
        assert_eq!(
            document["detail"],
            json!("the request body could not be read"),
            "{path}"
        );
    }

    let asked = node.asked();
    assert_eq!(asked.admitted.len(), 0);
    assert_eq!(asked.resources.len(), 0);
}

#[tokio::test]
async fn a_body_that_outgrows_the_limit_as_it_arrives_is_413_on_every_route_that_reads_one() {
    let node = Node::default();
    let token = bearer().await;
    let router = node.router(true, false);
    let half: &'static [u8] = &[b' '; MAX_BODY / 2 + 1];
    for path in [CREATE, "/v1/calls/c_1:cancel"] {
        let response = send(
            &router,
            streamed(path, &[("authorization", &token)], vec![Ok(half), Ok(half)]),
        )
        .await;

        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE, "{path}");
        let document = json_of(response).await;
        assert_eq!(
            document["detail"],
            json!("the request body is over the limit of the listener"),
            "{path}"
        );
    }

    let asked = node.asked();
    assert_eq!(asked.admitted.len(), 0);
    assert_eq!(asked.resources.len(), 0);
}

#[tokio::test]
async fn a_body_that_stalls_is_400_saying_it_did_not_arrive_in_time_on_every_route_that_reads_one()
{
    let gate = Gate::default();
    let node = Node::default().with_body_read_on(gate.wait());
    let token = bearer().await;
    let router = node.router(true, false);
    for (asked, path) in [CREATE, "/v1/calls/c_1:cancel"].into_iter().enumerate() {
        let request = stalled_after(path, &[("authorization", &token)], vec![b"{\"sku\":"]);
        let router = router.clone();
        let sent = tokio::spawn(async move { send(&router, request).await });

        gate.asked(asked + 1).await;
        assert_eq!(gate.durations(), vec![BODY_READ_TIMEOUT; asked + 1]);
        gate.end(asked);
        let response = answer_of(sent).await;

        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path}");
        let document = json_of(response).await;
        assert_eq!(
            document["detail"],
            json!("the request body did not arrive within the body read timeout of the listener"),
            "{path}"
        );
        assert_eq!(
            document["outcome"]["rejectReason"],
            json!("INVALID_ARGUMENT")
        );
    }

    let asked = node.asked();
    assert_eq!(asked.admitted.len(), 0);
    assert_eq!(asked.resources.len(), 0);
}

#[tokio::test]
async fn a_body_that_arrives_whole_is_read_under_one_body_read_timeout_which_is_not_spent() {
    let gate = Gate::default();
    let node = Node::default().with_body_read_on(gate.wait());

    let response = call(&node, &[], b"{}").await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(gate.durations(), vec![BODY_READ_TIMEOUT]);
    gate.dropped(1).await;
    assert_eq!(node.asked().admitted.len(), 1);
}

#[tokio::test]
async fn a_request_refused_before_its_body_is_read_waits_for_no_body() {
    let gate = Gate::default();
    let node = Node::default().with_body_read_on(gate.wait());

    let unknown = send(
        &node.router(true, false),
        request(Method::POST, "/v1/nothing", &[], b"{}"),
    )
    .await;
    let unauthenticated = send(
        &node.router(true, false),
        request(Method::POST, CREATE, &[], b"{}"),
    )
    .await;

    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(gate.durations(), Vec::<std::time::Duration>::new());
}

#[tokio::test]
async fn a_refusal_of_the_admission_is_told_by_the_one_status_table() {
    let cases = [
        (
            AdmissionError::Rejected(Rejection::UnknownOp),
            404,
            "REJECTED",
        ),
        (AdmissionError::Unavailable, 503, "UNAVAILABLE"),
        (
            AdmissionError::Throttled {
                quota: "per-sku".to_owned(),
                retry_after: std::time::Duration::from_millis(1_500),
                terms: None,
            },
            429,
            "THROTTLED",
        ),
    ];
    for (refused, status, code) in cases {
        let node = Node::default().programmed(Err(refused));

        let response = call(&node, &[], b"{}").await;

        assert_eq!(response.status().as_u16(), status);
        assert_eq!(header(&response, "ostrel-outcome").as_deref(), Some(code));
        assert_eq!(node.asked().responded.len(), 0);
    }
}

fn throttled_by(terms: Option<QuotaTerms>) -> AdmissionError {
    AdmissionError::Throttled {
        quota: "per-sku".to_owned(),
        retry_after: std::time::Duration::from_millis(1_500),
        terms,
    }
}

#[tokio::test]
async fn a_throttled_call_says_when_to_retry() {
    let node = Node::default().programmed(Err(throttled_by(None)));

    let response = call(&node, &[], b"{}").await;

    assert_eq!(header(&response, "retry-after").as_deref(), Some("2"));
}

#[tokio::test]
async fn a_call_throttled_by_a_rate_quota_carries_its_policy_and_what_is_left_of_it() {
    let node = Node::default().programmed(Err(throttled_by(Some(QuotaTerms::Rate {
        rate_per_second: 2.0,
        burst: 10,
    }))));

    let response = call(&node, &[], b"{}").await;

    assert_eq!(response.status().as_u16(), 429);
    assert_eq!(
        header(&response, "ratelimit-policy").as_deref(),
        Some("\"per-sku\";q=10;w=5")
    );
    assert_eq!(
        header(&response, "ratelimit").as_deref(),
        Some("\"per-sku\";r=0;t=2")
    );
}

#[tokio::test]
async fn a_window_under_a_second_is_told_as_one_second() {
    let node = Node::default().programmed(Err(throttled_by(Some(QuotaTerms::Rate {
        rate_per_second: 10.0,
        burst: 1,
    }))));

    let response = call(&node, &[], b"{}").await;

    assert_eq!(
        header(&response, "ratelimit-policy").as_deref(),
        Some("\"per-sku\";q=1;w=1")
    );
}

#[tokio::test]
async fn a_call_throttled_by_a_concurrency_quota_carries_its_limit_and_no_window() {
    let node = Node::default().programmed(Err(throttled_by(Some(QuotaTerms::Concurrency {
        max_in_flight: 4,
    }))));

    let response = call(&node, &[], b"{}").await;

    assert_eq!(
        header(&response, "ratelimit-policy").as_deref(),
        Some("\"per-sku\";q=4")
    );
    assert_eq!(
        header(&response, "ratelimit").as_deref(),
        Some("\"per-sku\";r=0;t=2")
    );
}

#[tokio::test]
async fn an_answer_that_names_no_quota_carries_no_ratelimit_header() {
    for refused in [throttled_by(None), AdmissionError::Unavailable] {
        let node = Node::default().programmed(Err(refused));

        let response = call(&node, &[], b"{}").await;

        assert_eq!(header(&response, "ratelimit-policy"), None);
        assert_eq!(header(&response, "ratelimit"), None);
    }
}

#[tokio::test]
async fn a_public_listener_reads_authorization_as_the_user_token_and_the_client_is_anonymous() {
    let node = Node::default();
    let token = access_token().await;

    let response = send(
        &node.router(false, false),
        request(
            Method::POST,
            CREATE,
            &[
                ("authorization", &format!("Bearer {token}")),
                ("ostrel-on-behalf-of", "Bearer someone-else"),
            ],
            b"{}",
        ),
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    let asked = node.asked();
    assert_eq!(asked.admitted[0].client_token, None);
    assert_eq!(
        asked.admitted[0].user_token.as_deref(),
        Some(token.as_str())
    );
}

#[tokio::test]
async fn a_listener_that_requires_client_auth_reads_the_user_token_from_on_behalf_of() {
    let node = Node::default();
    let client_token = access_token().await;
    let user_token = access_token().await;
    assert_ne!(client_token, user_token, "each token is signed afresh");

    let response = call_with(
        &client_token,
        &node,
        &[("ostrel-on-behalf-of", &format!("Bearer {user_token}"))],
        b"{}",
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    let asked = node.asked();
    assert_eq!(
        asked.admitted[0].client_token.as_deref(),
        Some(client_token.as_str())
    );
    assert_eq!(
        asked.admitted[0].user_token.as_deref(),
        Some(user_token.as_str())
    );
}

#[tokio::test]
async fn the_request_handed_to_the_admission_carries_the_caller_the_edge_identified() {
    let node = Node::default();
    let client_token = access_token().await;
    let user_token = access_token().await;

    let response = call_with(
        &client_token,
        &node,
        &[("ostrel-on-behalf-of", &format!("Bearer {user_token}"))],
        b"{}",
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    let asked = node.asked();
    let identified = asked.admitted[0]
        .identified
        .as_ref()
        .expect("the edge identified the caller before it read the body");
    assert_eq!(identified.client.id, crate::test_support::CLIENT);
}

#[tokio::test]
async fn an_accepted_call_is_answered_by_the_seam_with_the_caller_the_admission_identified() {
    let node = Node::default();

    let response = call(&node, &[], b"{}").await;

    let asked = node.asked();
    assert_eq!(
        header(&response, "x-test-answer"),
        Some(asked.responded[0].admitted.call_id.to_string())
    );
    assert_eq!(asked.responded[0].caller.client.id, "legacy-batch");
}

#[tokio::test]
async fn the_call_resource_routes_reach_the_seam_with_the_caller_and_never_the_admission() {
    let node = Node::default();
    let token = bearer().await;
    let router = node.router(true, false);
    for (method, path) in [
        (Method::GET, "/v1/calls/c_1"),
        (Method::GET, "/v1/calls/c_1/events"),
        (Method::POST, "/v1/calls/c_1:cancel"),
        (Method::POST, "/v1/ops/acme.orders.v1.Orders/Create:cancel"),
    ] {
        let response = send(
            &router,
            request(
                method,
                path,
                &[("authorization", &token)],
                br#"{"reason":"r"}"#,
            ),
        )
        .await;
        assert_eq!(
            header(&response, "x-test-answer").as_deref(),
            Some("resource"),
            "{path}"
        );
    }

    let asked = node.asked();
    assert_eq!(asked.admitted.len(), 0);
    let reached: Vec<&Route> = asked
        .resources
        .iter()
        .map(|request| &request.route)
        .collect();
    assert_eq!(
        reached,
        [
            &Route::Call {
                call_id: "c_1".to_owned()
            },
            &Route::CallEvents {
                call_id: "c_1".to_owned()
            },
            &Route::CancelCall {
                call_id: "c_1".to_owned()
            },
            &Route::CancelByKey {
                op: "acme.orders.v1.Orders/Create".to_owned()
            },
        ]
    );
    assert_eq!(asked.resources[3].body, br#"{"reason":"r"}"#.as_slice());
    assert_eq!(asked.resources[0].caller.client.id, "legacy-batch");
}

#[tokio::test]
async fn a_call_resource_request_with_no_token_is_unauthorized_before_the_seam_hears_of_it() {
    let node = Node::default();

    let response = send(
        &node.router(true, false),
        request(Method::GET, "/v1/calls/c_1", &[], b""),
    )
    .await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(node.asked().resources.len(), 0);
}

#[tokio::test]
async fn a_path_that_is_no_route_is_404_and_one_with_the_wrong_method_is_405_naming_the_right_one()
{
    let node = Node::default();
    let router = node.router(true, false);

    let missing = send(&router, request(Method::POST, "/v2/ops/x", &[], b"")).await;
    let wrong = send(&router, request(Method::GET, CREATE, &[], b"")).await;

    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(wrong.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(header(&wrong, "allow").as_deref(), Some("POST"));
}

fn preflight(origin: &str) -> axum::http::Request<axum::body::Body> {
    request(
        Method::OPTIONS,
        CREATE,
        &[
            ("origin", origin),
            ("access-control-request-method", "POST"),
            (
                "access-control-request-headers",
                "authorization, content-type, x-acme-region",
            ),
        ],
        b"",
    )
}

#[tokio::test]
async fn a_preflight_is_answered_without_a_token_and_never_reaches_authentication_or_the_admission()
{
    let node = Node::default();

    let response = send(&node.router(true, true), preflight(SITE)).await;

    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        header(&response, "access-control-allow-origin").as_deref(),
        Some(SITE)
    );
    assert_eq!(
        header(&response, "access-control-allow-headers").as_deref(),
        Some("authorization, content-type, x-acme-region")
    );
    assert_eq!(header(&response, "access-control-allow-credentials"), None);
    assert_eq!(node.asked().admitted.len(), 0);
}

#[tokio::test]
async fn a_listener_without_cors_does_not_answer_a_preflight_and_asks_for_a_token_as_for_any_request()
 {
    let node = Node::default();

    let response = send(&node.router(true, false), preflight(SITE)).await;

    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(header(&response, "access-control-allow-origin"), None);
    assert_eq!(header(&response, "vary"), None);
}

#[tokio::test]
async fn every_response_of_a_listener_with_cors_varies_by_origin_and_an_allowed_origin_may_read_the_call_headers()
 {
    let node = Node::default();
    let router = node.router(true, true);

    let refused = send(
        &router,
        request(Method::POST, CREATE, &[("origin", SITE)], b"{}"),
    )
    .await;
    let token = bearer().await;
    let accepted = send(
        &router,
        request(
            Method::POST,
            CREATE,
            &[("origin", SITE), ("authorization", &token)],
            b"{}",
        ),
    )
    .await;
    let elsewhere = send(
        &router,
        request(
            Method::POST,
            CREATE,
            &[("origin", "https://evil.example")],
            b"{}",
        ),
    )
    .await;

    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    for response in [&refused, &accepted] {
        assert_eq!(header(response, "vary").as_deref(), Some("Origin"));
        assert_eq!(
            header(response, "access-control-allow-origin").as_deref(),
            Some(SITE)
        );
        assert!(
            header(response, "access-control-expose-headers")
                .unwrap()
                .contains("Location")
        );
    }
    assert_eq!(header(&elsewhere, "vary").as_deref(), Some("Origin"));
    assert_eq!(header(&elsewhere, "access-control-allow-origin"), None);
}

#[tokio::test]
async fn a_credential_the_edge_refuses_is_counted_once_under_the_reason_it_was_decided() {
    let node = Node::default();
    let mut not_text = request(Method::POST, CREATE, &[], b"{}");
    not_text.headers_mut().insert(
        "authorization",
        axum::http::HeaderValue::from_bytes(&[0xff]).unwrap(),
    );
    send(&node.router(true, false), not_text).await;
    assert_eq!(node.refused(AuthFailureReason::Malformed), 1);

    send(
        &node.router(true, false),
        request(Method::POST, CREATE, &[], b"{}"),
    )
    .await;
    assert_eq!(node.refused(AuthFailureReason::Missing), 1);

    send(
        &node.router(true, false),
        request(
            Method::POST,
            CREATE,
            &[("authorization", "Basic abc")],
            b"{}",
        ),
    )
    .await;
    assert_eq!(node.refused(AuthFailureReason::Malformed), 2);
}

#[tokio::test]
async fn a_user_token_that_is_no_bearer_token_is_counted_on_a_listener_without_client_auth() {
    let node = Node::default();

    let response = send(
        &node.router(false, false),
        request(
            Method::POST,
            CREATE,
            &[("authorization", "Basic abc")],
            b"{}",
        ),
    )
    .await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(node.refused(AuthFailureReason::Malformed), 1);
}

#[tokio::test]
async fn a_request_that_authenticates_counts_no_failure() {
    let node = Node::default();

    let response = call(&node, &[], b"{}").await;

    assert_eq!(response.status(), StatusCode::OK);
    for reason in AuthFailureReason::ALL {
        assert_eq!(node.refused(reason), 0, "{reason:?}");
    }
}
