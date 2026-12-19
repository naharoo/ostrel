use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, WWW_AUTHENTICATE};
use axum::http::{Method, Request, StatusCode};
use ostrel_core::audit::{AuditFilter, AuditLog, AuditRecord, Cursor, Page, Paged};
use ostrel_gateway_proto::identifiers::Ts;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::*;
use crate::admin_api::test_support::{
    CapturedLog, Queries, admin_token, control_auth, now, operator_token, roleless_token,
    scripted_check, scripted_push, scripted_read, unreachable_reads, unreachable_writes,
    viewer_token,
};

type AuditQuery = (AuditFilter, Page);

struct Answer {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: Value,
}

fn record(id: &str) -> AuditRecord {
    AuditRecord {
        id: id.to_owned(),
        at_unix_us: 1_800_000_000_000_000,
        surface: "admin_api".to_owned(),
        subject: "root".to_owned(),
        client_id: "ostrel-cli".to_owned(),
        ip: "10.0.0.1".to_owned(),
        action: "contract.pushed".to_owned(),
        target: "acme.orders.v1".to_owned(),
        details: vec![("detail".to_owned(), "compatible".to_owned())],
        outcome: "accepted".to_owned(),
        trace_id: "4bf92f3577b34da6a3ce929d0e0e4736".to_owned(),
    }
}

fn app(reads: AdminReads) -> Router {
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
        reads,
    })
}

fn audit_app(
    answer: impl Fn() -> Result<Paged<AuditRecord>, ReadError> + Send + Sync + 'static,
) -> (Router, Queries<AuditQuery>) {
    let (audit, queries) = scripted_read(answer);
    (
        app(AdminReads {
            audit,
            ..unreachable_reads()
        }),
        queries,
    )
}

fn empty_page() -> Paged<AuditRecord> {
    Paged {
        items: Vec::new(),
        next: None,
    }
}

fn get(path: &str, token: Option<&str>) -> Request<Body> {
    let mut request = Request::builder().method(Method::GET).uri(path);
    if let Some(token) = token {
        request = request.header(AUTHORIZATION, format!("Bearer {token}"));
    }
    request.body(Body::empty()).unwrap()
}

async fn send(app: Router, mut request: Request<Body>) -> Answer {
    request.extensions_mut().insert(ConnectInfo(SocketAddr::new(
        IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
        40_000,
    )));
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    Answer {
        status,
        headers,
        body: serde_json::from_slice(&body).unwrap(),
    }
}

fn first(limit: u32) -> Page {
    Page {
        after: None,
        limit: std::num::NonZeroU32::new(limit).unwrap(),
    }
}

#[tokio::test]
async fn a_viewer_asking_for_the_audit_log_is_refused_and_the_refusal_is_audited() {
    let (app, queries) = audit_app(|| Ok(empty_page()));
    let token = viewer_token();
    let log = CapturedLog::default();

    let answer = {
        let _guard = log.guard();
        send(app, get("/api/v1/audit", Some(token.expose()))).await
    };

    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(
        answer.headers.get(CONTENT_TYPE).unwrap(),
        "application/problem+json"
    );
    assert_eq!(answer.body["type"], "urn:ostrel:control:forbidden");
    assert_eq!(answer.body["status"], 403);
    assert_eq!(
        answer.body["detail"],
        "the `admin` role is required and the bearer token grants `viewer`"
    );
    assert_eq!(queries.received().len(), 0);
    let audited = log.text();
    assert!(audited.contains("subject=ann"), "{audited}");
    assert!(audited.contains("action=control.denied"), "{audited}");
    assert!(audited.contains("outcome=denied"), "{audited}");
    assert!(
        audited.contains(
            "details=detail=GET /api/v1/audit needs the `admin` role and the bearer token grants `viewer`"
        ),
        "{audited}"
    );
}

#[tokio::test]
async fn an_operator_asking_for_the_audit_log_is_refused_naming_its_role() {
    let (app, queries) = audit_app(|| Ok(empty_page()));
    let token = operator_token();

    let answer = send(app, get("/api/v1/audit", Some(token.expose()))).await;

    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(
        answer.body["detail"],
        "the `admin` role is required and the bearer token grants `operator`"
    );
    assert_eq!(queries.received().len(), 0);
}

#[tokio::test]
async fn a_request_without_a_token_for_the_audit_log_is_unauthorized_and_reads_nothing() {
    let (app, queries) = audit_app(|| Ok(empty_page()));

    let answer = send(app, get("/api/v1/audit", None)).await;

    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.headers.get(WWW_AUTHENTICATE).unwrap(), "Bearer");
    assert_eq!(queries.received().len(), 0);
}

#[tokio::test]
async fn a_token_that_grants_no_role_is_forbidden_on_every_read() {
    let token = roleless_token();
    for path in ["/api/v1/me", "/api/v1/audit"] {
        let (app, queries) = audit_app(|| Ok(empty_page()));

        let answer = send(app, get(path, Some(token.expose()))).await;

        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(
            answer.body["detail"],
            "the bearer token grants no control role"
        );
        assert_eq!(queries.received().len(), 0);
    }
}

#[tokio::test]
async fn a_post_to_a_read_is_a_method_not_allowed() {
    let (app, _queries) = audit_app(|| Ok(empty_page()));
    let token = admin_token();
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/audit")
        .header(AUTHORIZATION, format!("Bearer {}", token.expose()))
        .body(Body::empty())
        .unwrap();

    let answer = send(app, request).await;

    assert_eq!(answer.status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn me_names_the_subject_and_every_role_it_holds() {
    for (token, role, roles) in [
        (viewer_token(), "viewer", json!(["viewer"])),
        (operator_token(), "operator", json!(["viewer", "operator"])),
        (
            admin_token(),
            "admin",
            json!(["viewer", "operator", "admin"]),
        ),
    ] {
        let (app, _queries) = audit_app(|| Ok(empty_page()));

        let answer = send(app, get("/api/v1/me", Some(token.expose()))).await;

        assert_eq!(answer.status, StatusCode::OK);
        assert_eq!(answer.body["role"], role);
        assert_eq!(answer.body["roles"], roles);
    }
}

#[tokio::test]
async fn me_is_the_subject_of_the_token() {
    let (app, _queries) = audit_app(|| Ok(empty_page()));
    let token = viewer_token();

    let answer = send(app, get("/api/v1/me", Some(token.expose()))).await;

    assert_eq!(
        answer.body,
        json!({"subject": "ann", "role": "viewer", "roles": ["viewer"]})
    );
}

#[tokio::test]
async fn an_audit_read_without_a_query_asks_the_first_fifty_of_everything() {
    let (app, queries) = audit_app(|| Ok(empty_page()));
    let token = admin_token();

    let answer = send(app, get("/api/v1/audit", Some(token.expose()))).await;

    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.body, json!({"items": []}));
    assert_eq!(
        queries.received(),
        vec![(AuditFilter::default(), first(50))]
    );
}

#[tokio::test]
async fn an_audit_read_passes_its_filters_its_cursor_and_its_limit_to_the_read() {
    let (app, queries) = audit_app(|| Ok(empty_page()));
    let token = admin_token();

    let answer = send(
        app,
        get(
            "/api/v1/audit?action=contract.pushed&since=1767225600000000&cursor=1767-9&limit=500",
            Some(token.expose()),
        ),
    )
    .await;

    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(
        queries.received(),
        vec![(
            AuditFilter {
                action: Some("contract.pushed".to_owned()),
                since: Some(Ts::try_from(1_767_225_600_000_000).unwrap()),
            },
            Page {
                after: Some(Cursor::try_from("1767-9").unwrap()),
                limit: std::num::NonZeroU32::new(500).unwrap(),
            }
        )]
    );
}

#[tokio::test]
async fn an_audit_page_is_its_items_in_camel_case_and_the_cursor_of_the_next_page() {
    let (app, _queries) = audit_app(|| {
        Ok(Paged {
            items: vec![record("e2"), record("e1")],
            next: Some(Cursor::try_from("1767-1").unwrap()),
        })
    });
    let token = admin_token();

    let answer = send(app, get("/api/v1/audit", Some(token.expose()))).await;

    let event = |id: &str| {
        json!({
            "id": id,
            "atUnixUs": 1_800_000_000_000_000_i64,
            "actor": {
                "surface": "admin_api",
                "subject": "root",
                "clientId": "ostrel-cli",
                "ip": "10.0.0.1"
            },
            "action": "contract.pushed",
            "target": "acme.orders.v1",
            "details": {"detail": "compatible"},
            "outcome": "accepted",
            "traceId": "4bf92f3577b34da6a3ce929d0e0e4736"
        })
    };
    assert_eq!(
        answer.body,
        json!({"items": [event("e2"), event("e1")], "next": "1767-1"})
    );
}

#[tokio::test]
async fn a_malformed_query_is_a_bad_request_with_the_exact_problem_and_no_read() {
    let token = admin_token();
    for (query, detail) in [
        (
            "limit=0",
            "the `limit` must be a whole number from 1 to 500",
        ),
        (
            "limit=501",
            "the `limit` must be a whole number from 1 to 500",
        ),
        (
            "limit=many",
            "the `limit` must be a whole number from 1 to 500",
        ),
        ("cursor=", "the query's `cursor` is empty"),
        ("action=", "the query's `action` is empty"),
        (
            "since=last-week",
            "the `since` must be microseconds since the Unix epoch",
        ),
        ("op=a.b", "the query has an unknown parameter `op`"),
        ("action=a&action=b", "the query names `action` twice"),
    ] {
        let (app, queries) = audit_app(|| Ok(empty_page()));

        let answer = send(
            app,
            get(&format!("/api/v1/audit?{query}"), Some(token.expose())),
        )
        .await;

        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(
            answer.headers.get(CONTENT_TYPE).unwrap(),
            "application/problem+json"
        );
        assert_eq!(answer.body["type"], "urn:ostrel:control:bad-request");
        assert_eq!(answer.body["detail"], detail, "{query}");
        assert_eq!(queries.received().len(), 0, "{query}");
    }
}

#[tokio::test]
async fn a_cursor_the_read_refuses_is_a_bad_request_with_the_reads_reason() {
    let (app, _queries) = audit_app(|| {
        Err(ReadError::Invalid(
            "the cursor is not one this listing issued".to_owned(),
        ))
    });
    let token = admin_token();

    let answer = send(app, get("/api/v1/audit?cursor=zzz", Some(token.expose()))).await;

    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.body["type"], "urn:ostrel:control:bad-request");
    assert_eq!(
        answer.body["detail"],
        "the cursor is not one this listing issued"
    );
}

#[tokio::test]
async fn a_read_that_cannot_be_answered_is_unavailable_and_one_that_fails_is_internal() {
    let token = admin_token();
    for (error, status, kind) in [
        (
            ReadError::Unavailable("the Backend did not answer".to_owned()),
            StatusCode::SERVICE_UNAVAILABLE,
            "urn:ostrel:control:unavailable",
        ),
        (
            ReadError::Internal("the read failed".to_owned()),
            StatusCode::INTERNAL_SERVER_ERROR,
            "urn:ostrel:control:internal",
        ),
    ] {
        let detail = error.to_string();
        let (app, _queries) = audit_app(move || Err(error.clone()));

        let answer = send(app, get("/api/v1/audit", Some(token.expose()))).await;

        assert_eq!(answer.status, status);
        assert_eq!(answer.body["type"], kind);
        assert_eq!(answer.body["detail"], detail);
    }
}

#[tokio::test]
async fn a_read_route_other_than_the_ones_built_is_not_found() {
    let app = app(AdminReads {
        ..unreachable_reads()
    });
    let token = admin_token();

    let answer = send(app, get("/api/v1/nowhere", Some(token.expose()))).await;

    assert_eq!(answer.status, StatusCode::NOT_FOUND);
}

fn open_app() -> Router {
    let (check, _) = scripted_check(|| unreachable!("no check is asked"));
    let (push, _) = scripted_push(|| unreachable!("no push is asked"));
    router(AdminApiState {
        source: test_support::source(1_000, &[]),
        failures: AuthFailures::default(),
        auth: Arc::new(ControlAuth::open_to_anyone()),
        check,
        push,
        now: Arc::new(now),
        audit: Arc::new(AuditLog::log_only(Arc::new(|| {
            Some(Ts::try_from(1_800_000_000_000_000).unwrap())
        }))),
        writes: unreachable_writes(),
        reads: AdminReads {
            audit: scripted_read(|| Ok(empty_page())).0,
            ..unreachable_reads()
        },
    })
}

#[tokio::test]
async fn a_control_port_that_asks_no_token_answers_a_request_without_one_as_an_admin() {
    let log = CapturedLog::default();

    let (me, audit) = {
        let _guard = log.guard();
        (
            send(open_app(), get("/api/v1/me", None)).await,
            send(open_app(), get("/api/v1/audit", None)).await,
        )
    };

    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(
        me.body,
        json!({"subject": "dev", "role": "admin", "roles": ["viewer", "operator", "admin"]})
    );
    assert_eq!(audit.status, StatusCode::OK);
    assert!(!log.text().contains("control.denied"), "{}", log.text());
}

#[tokio::test]
async fn a_control_port_that_asks_no_token_ignores_the_one_it_is_sent() {
    let answer = send(open_app(), get("/api/v1/me", Some("not even a token"))).await;

    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.body["subject"], "dev");
}

#[tokio::test]
async fn a_control_port_that_asks_no_token_ignores_a_header_that_is_no_bearer_header() {
    let mut request = get("/api/v1/me", None);
    request
        .headers_mut()
        .insert(AUTHORIZATION, "Basic dXNlcjpwYXNz".parse().unwrap());

    let answer = send(open_app(), request).await;

    assert_eq!(answer.status, StatusCode::OK);
}

fn paged_by_cursor() -> AdminReads {
    let audit = Read::new(|(_filter, page): AuditQuery| {
        let answer = match page.after.as_ref().map(Cursor::as_str) {
            None => (Vec::new(), Some("c1")),
            Some("c1") => (vec![record("a1")], Some("c2")),
            Some("c2") => (Vec::new(), Some("c3")),
            Some("c3") => (vec![record("a2")], None),
            Some(other) => panic!("the route made up the cursor {other}"),
        };
        let paged = Paged {
            items: answer.0,
            next: answer.1.map(|cursor| Cursor::try_from(cursor).unwrap()),
        };
        Box::pin(async move { Ok(paged) }) as ReadFuture<Paged<AuditRecord>>
    });
    AdminReads {
        audit,
        ..unreachable_reads()
    }
}

#[tokio::test]
async fn an_empty_page_with_a_next_and_a_short_page_pass_through_unchanged() {
    let token = admin_token();

    let empty = send(
        app(paged_by_cursor()),
        get("/api/v1/audit", Some(token.expose())),
    )
    .await;
    let short = send(
        app(paged_by_cursor()),
        get("/api/v1/audit?cursor=c1", Some(token.expose())),
    )
    .await;

    assert_eq!(empty.status, StatusCode::OK);
    assert_eq!(empty.body, json!({"items": [], "next": "c1"}));
    assert_eq!(short.status, StatusCode::OK);
    assert_eq!(short.body["items"].as_array().unwrap().len(), 1);
    assert_eq!(short.body["items"][0]["id"], "a1");
    assert_eq!(short.body["next"], "c2");
}

#[tokio::test]
async fn a_client_that_follows_the_cursors_through_empty_pages_reaches_every_record() {
    let token = admin_token();
    let mut reached = Vec::new();
    let mut path = "/api/v1/audit".to_owned();

    for _ in 0..4 {
        let answer = send(app(paged_by_cursor()), get(&path, Some(token.expose()))).await;
        assert_eq!(answer.status, StatusCode::OK);
        reached.extend(
            answer.body["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item["id"].as_str().unwrap().to_owned()),
        );
        match answer.body["next"].as_str() {
            Some(next) => path = format!("/api/v1/audit?cursor={next}"),
            None => break,
        }
    }

    assert_eq!(reached, vec!["a1".to_owned(), "a2".to_owned()]);
    assert_eq!(path, "/api/v1/audit?cursor=c3");
}
