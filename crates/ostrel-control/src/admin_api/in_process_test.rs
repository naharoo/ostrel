//! The UI asks the Admin API's routes in process, as a person it has already signed in: the token gate is not
//! asked, the role gate is, and what is audited names the surface `ui`.

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode};
use ostrel_auth::cel::Attributes;
use ostrel_auth::control::{ControlPrincipal, ControlRole};
use ostrel_gateway_proto::identifiers::RegId;
use tower::ServiceExt;

use super::test_support::{
    CapturedLog, app_over, app_writing, scripted_write, send_raw, unreachable_reads,
    unreachable_writes,
};
use super::*;

const REG: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";

fn principal(role: ControlRole) -> ControlPrincipal {
    ControlPrincipal {
        subject: "ann".to_owned(),
        control: Attributes::default(),
        role: Some(role),
    }
}

async fn ask(
    app: Router,
    method: Method,
    path: &str,
    in_process: Option<InProcess>,
    header: Option<(&str, &str)>,
) -> (StatusCode, String) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some((name, value)) = header {
        request = request.header(name, value);
    }
    let mut request = request.body(Body::empty()).unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo(std::net::SocketAddr::from((
            [10, 0, 0, 1],
            40_000,
        ))));
    if let Some(in_process) = in_process {
        request.extensions_mut().insert(in_process);
    }
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

fn as_ui(role: ControlRole) -> InProcess {
    InProcess {
        principal: principal(role),
        source: Source::unknown(),
        surface: "ui",
    }
}

fn removing() -> Router {
    let (remove_registration, _commands) = scripted_write(|| {
        Ok(Some(RemovedRegistration {
            reg_id: REG.parse::<RegId>().unwrap(),
            client_id: "orders-app".to_owned(),
            group: "blue".to_owned(),
            ops: vec!["acme.orders.v1.Orders/Create".to_owned()],
        }))
    });
    app_writing(AdminWrites {
        remove_registration,
        ..unreachable_writes()
    })
}

#[tokio::test]
async fn an_in_process_request_needs_no_token() {
    let (status, body) = ask(
        app_over(unreachable_reads()),
        Method::GET,
        "/api/v1/me",
        Some(as_ui(ControlRole::Viewer)),
        None,
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("\"subject\":\"ann\""), "{body}");
}

#[tokio::test]
async fn the_same_request_over_the_wire_without_the_marker_is_still_unauthorized() {
    let (status, _body) = ask(
        app_over(unreachable_reads()),
        Method::GET,
        "/api/v1/me",
        None,
        None,
    )
    .await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_marker_cannot_be_forged_by_a_header() {
    let (status, _body) = ask(
        app_over(unreachable_reads()),
        Method::GET,
        "/api/v1/me",
        None,
        Some(("x-ostrel-in-process", "true")),
    )
    .await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn an_in_process_request_still_needs_the_role_of_its_route_and_is_audited_denied_with_the_surface_ui()
 {
    let log = CapturedLog::default();
    let guard = log.guard();

    let (status, _body) = ask(
        removing(),
        Method::DELETE,
        &format!("/api/v1/registrations/{REG}"),
        Some(as_ui(ControlRole::Viewer)),
        None,
    )
    .await;

    drop(guard);
    assert_eq!(status, StatusCode::FORBIDDEN);
    let text = log.text();
    let line = text
        .lines()
        .find(|line| line.contains("action=control.denied"))
        .unwrap_or_else(|| panic!("{text}"));
    for expected in ["surface=ui ", "subject=ann ", "outcome=denied "] {
        assert!(line.contains(expected), "{expected}: {line}");
    }
}

#[tokio::test]
async fn an_in_process_write_is_audited_with_the_surface_ui() {
    let log = CapturedLog::default();
    let guard = log.guard();

    let (status, _body) = ask(
        removing(),
        Method::DELETE,
        &format!("/api/v1/registrations/{REG}"),
        Some(as_ui(ControlRole::Operator)),
        None,
    )
    .await;

    drop(guard);
    assert_eq!(status, StatusCode::OK);
    let text = log.text();
    let line = text
        .lines()
        .find(|line| line.contains("action=registration.force_removed"))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(
        line.contains("surface=ui ") && line.contains("outcome=accepted "),
        "{line}"
    );
}

#[tokio::test]
async fn a_request_over_the_wire_is_audited_with_the_surface_admin_api() {
    let log = CapturedLog::default();
    let guard = log.guard();

    let _answer = send_raw(
        removing(),
        Method::DELETE,
        &format!("/api/v1/registrations/{REG}"),
        &[],
        [10, 0, 0, 1],
    )
    .await;

    drop(guard);
    assert!(log.text().contains("surface=admin_api "), "{}", log.text());
}
