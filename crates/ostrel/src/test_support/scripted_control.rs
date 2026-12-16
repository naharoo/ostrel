//! A control port that answers a script, for the tests of the commands that call it.

use std::sync::{Arc, Mutex, PoisonError};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};

/// What the scripted port answers to one request.
#[derive(Debug, Clone)]
pub(crate) struct Answer {
    pub status: u16,
    pub content_type: &'static str,
    pub body: String,
    pub location: Option<String>,
}

impl Answer {
    pub(crate) fn json(status: u16, body: &str) -> Self {
        Self {
            status,
            content_type: "application/json",
            body: body.to_owned(),
            location: None,
        }
    }

    /// An answer that sends the client on to `location`.
    pub(crate) fn redirect(status: u16, location: &str) -> Self {
        Self {
            location: Some(location.to_owned()),
            ..Self::json(status, "{}")
        }
    }

    pub(crate) fn problem(status: u16, body: &str) -> Self {
        Self {
            status,
            content_type: "application/problem+json",
            body: body.to_owned(),
            location: None,
        }
    }
}

/// What one request that reached the scripted port carried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Seen {
    pub method: String,
    pub path: String,
    pub query: Option<String>,
    pub authorization: Option<String>,
    pub content_type: Option<String>,
    pub body: String,
}

struct Script {
    answers: Vec<Answer>,
    routes: Vec<(String, Answer)>,
    seen: Vec<Seen>,
}

type Shared = Arc<Mutex<Script>>;

/// The base URL of a scripted port and what it has seen. It answers its answers in order, one per request,
/// and a request beyond them with a 599 that says so; a port started by path answers every request to a
/// path with that path's answer, and any other path with the 599.
pub(crate) struct ScriptedControl {
    pub url: String,
    script: Shared,
}

impl ScriptedControl {
    pub(crate) async fn start(answers: Vec<Answer>) -> Self {
        Self::start_with(|_url| answers).await
    }

    /// Starts a port whose answers name the port's own URL, which is known only once it is bound.
    pub(crate) async fn start_with(answers: impl FnOnce(&str) -> Vec<Answer>) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port is bound");
        let url = format!("http://{}", listener.local_addr().expect("a bound address"));
        let answers = answers(&url);
        Self::serve(listener, url, answers, Vec::new())
    }

    /// Starts a port that answers by the path asked, whatever the order of the requests; the routes are
    /// made once the port's own URL is known.
    pub(crate) async fn start_by_path(
        routes: impl FnOnce(&str) -> Vec<(&'static str, Answer)>,
    ) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port is bound");
        let url = format!("http://{}", listener.local_addr().expect("a bound address"));
        let routes = routes(&url)
            .into_iter()
            .map(|(path, answer)| (path.to_owned(), answer))
            .collect();
        Self::serve(listener, url, Vec::new(), routes)
    }

    fn serve(
        listener: tokio::net::TcpListener,
        url: String,
        answers: Vec<Answer>,
        routes: Vec<(String, Answer)>,
    ) -> Self {
        let script: Shared = Arc::new(Mutex::new(Script {
            answers: answers.into_iter().rev().collect(),
            routes,
            seen: Vec::new(),
        }));
        let app = axum::Router::new()
            .fallback(record)
            .with_state(Arc::clone(&script));
        tokio::spawn(async move { axum::serve(listener, app).await });
        Self { url, script }
    }

    pub(crate) fn seen(&self) -> Vec<Seen> {
        self.script
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .seen
            .clone()
    }
}

async fn record(
    State(script): State<Shared>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let header_text = |name: header::HeaderName| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    let mut script = script.lock().unwrap_or_else(PoisonError::into_inner);
    script.seen.push(Seen {
        method: method.to_string(),
        path: uri.path().to_owned(),
        query: uri.query().map(str::to_owned),
        authorization: header_text(header::AUTHORIZATION),
        content_type: header_text(header::CONTENT_TYPE),
        body: String::from_utf8_lossy(&body).into_owned(),
    });
    let routed = script
        .routes
        .iter()
        .find(|(path, _answer)| path == uri.path())
        .map(|(_path, answer)| answer.clone());
    match routed.or_else(|| script.answers.pop()) {
        Some(answer) => {
            let mut response = (
                StatusCode::from_u16(answer.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                [(header::CONTENT_TYPE, answer.content_type)],
                answer.body,
            )
                .into_response();
            if let Some(location) = answer.location
                && let Ok(value) = header::HeaderValue::from_str(&location)
            {
                response.headers_mut().insert(header::LOCATION, value);
            }
            response
        }
        None => (
            StatusCode::from_u16(599).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            "unscripted",
        )
            .into_response(),
    }
}

#[cfg(test)]
#[path = "scripted_control_test.rs"]
mod scripted_control_test;
