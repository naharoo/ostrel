//! The UI asks the Admin API's routes in process, as the person signed in: the same handlers, the same answers
//! and the same problems as over the wire, with no socket and no token, and every record audited with the
//! surface `ui`.

use axum::body::Body;
use axum::extract::Request;
use axum::http::header::CONTENT_TYPE;
use axum::http::{Method, StatusCode};
use serde_json::Value;
use tower::ServiceExt;

use super::UiState;
use super::access::Signed;
use super::view::J;
use crate::admin_api::InProcess;

/// What a route answered.
pub(super) struct Answer {
    pub(super) status: StatusCode,
    /// The JSON the route gave; null where it gave none.
    pub(super) body: Value,
    now: i64,
}

impl Answer {
    pub(super) fn is_ok(&self) -> bool {
        self.status.is_success()
    }

    pub(super) fn j(&self) -> J {
        J::new(self.body.clone(), self.now)
    }

    /// The text of the problem a route answered with.
    pub(super) fn detail(&self) -> String {
        match self.body.get("detail").and_then(Value::as_str) {
            Some(detail) => detail.to_owned(),
            None => format!("the control plane answered {}", self.status),
        }
    }
}

/// What of the UI's own request an in-process ask carries on: the trace it belongs to and where it came from.
#[derive(Clone)]
pub(super) struct Via {
    traceparent: Option<axum::http::HeaderValue>,
    source: crate::Source,
}

/// A body to send with a request: its type and its bytes.
pub(super) struct Sent {
    pub(super) content_type: String,
    pub(super) bytes: Vec<u8>,
}

impl UiState {
    /// The instant the pages tell time from.
    pub(super) fn now_us(&self) -> i64 {
        let elapsed = (self.now)()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .unwrap_or_default();
        i64::try_from(elapsed.as_micros()).unwrap_or(i64::MAX)
    }

    pub(super) fn via(&self, request: &Request) -> Via {
        Via {
            traceparent: request.headers().get("traceparent").cloned(),
            source: self.source.locate(request),
        }
    }

    pub(super) async fn ask(
        &self,
        signed: &Signed,
        from: &Via,
        method: Method,
        target: &str,
        sent: Option<Sent>,
    ) -> Answer {
        let mut builder = Request::builder().method(method).uri(target);
        if let Some(traceparent) = &from.traceparent {
            builder = builder.header("traceparent", traceparent);
        }
        let body = match sent {
            Some(sent) => {
                builder = builder.header(CONTENT_TYPE, sent.content_type);
                Body::from(sent.bytes)
            }
            None => Body::empty(),
        };
        let Ok(mut request) = builder.body(body) else {
            return self.unanswered("the request to the control plane could not be made");
        };
        request.extensions_mut().insert(InProcess {
            principal: signed.principal.clone(),
            source: from.source,
            surface: "ui",
        });
        let Ok(response) = self.admin.clone().oneshot(request).await;
        let (parts, body) = response.into_parts();
        let bytes = axum::body::to_bytes(body, usize::MAX)
            .await
            .unwrap_or_default();
        Answer {
            status: parts.status,
            body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            now: self.now_us(),
        }
    }

    pub(super) async fn get(&self, signed: &Signed, from: &Via, target: &str) -> Answer {
        self.ask(signed, from, Method::GET, target, None).await
    }

    fn unanswered(&self, detail: &str) -> Answer {
        Answer {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            body: serde_json::json!({"detail": detail}),
            now: self.now_us(),
        }
    }
}
