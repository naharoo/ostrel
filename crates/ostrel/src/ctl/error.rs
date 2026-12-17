//! Why a command of `ostrel ctl` did not answer.

use serde_json::Value;

use super::login::LoginError;
use crate::control_client::ClientError;
use crate::credentials::CredentialError;
use crate::run::Exit;
use crate::terminal;
use crate::token::{SERVER_VAR, TOKEN_VAR};

/// The problem type of a write the Backend may have applied.
const UNCONFIRMED: &str = "urn:ostrel:control:unconfirmed";

#[derive(Debug, thiserror::Error)]
pub(crate) enum CtlError {
    #[error("no control plane is named: give --server or set {SERVER_VAR}")]
    NoServer,
    #[error("no bearer token: log in or set `{TOKEN_VAR}`")]
    NoToken,
    #[error(transparent)]
    Credentials(#[from] CredentialError),
    #[error(transparent)]
    Client(#[from] ClientError),
    #[error("{}", problem_text(*status, title, detail.as_deref(), kind.as_deref()))]
    Problem {
        status: u16,
        title: String,
        detail: Option<String>,
        kind: Option<String>,
    },
    #[error(transparent)]
    Login(#[from] LoginError),
    #[error("`login` and `logout` ask the control plane for nothing")]
    NothingToAsk,
    #[error("cancel-bulk needs at least one filter: --op, --client-id, --tenant or --state")]
    NoFilter,
    #[error(
        "two requests running cancelled no call and the control plane says more remain: stopping instead of asking again"
    )]
    NoProgress,
    #[error("cancelled {cancelled} calls before the next request failed: {cause}")]
    BulkInterrupted {
        cancelled: u64,
        cause: Box<CtlError>,
    },
    #[error(
        "the control plane gave the cursor `{}` again: stopping instead of reading the same page again",
        terminal::safe(cursor)
    )]
    RepeatedCursor { cursor: String },
    #[error(
        "the list went on after {} pages: stopping instead of reading on",
        super::api::PAGES_BOUND
    )]
    TooManyPages,
    #[error(
        "`{name}` is not accepted as a name: a path resolves it as a dot segment, so the request would go to another route"
    )]
    DotSegment { name: String },
    #[error("the control plane answered {status}: {}", terminal::safe(body))]
    Unexpected { status: u16, body: String },
    #[error(
        "the control plane answered {status} without `items`: {}",
        terminal::safe(body)
    )]
    NoItems { status: u16, body: String },
}

fn problem_text(status: u16, title: &str, detail: Option<&str>, kind: Option<&str>) -> String {
    let mut text = format!("{} ({status})", terminal::safe(title));
    if let Some(detail) = detail {
        text.push_str(": ");
        text.push_str(&terminal::safe(detail));
    }
    if status == 401 {
        text.push_str("\nlog in or set `");
        text.push_str(TOKEN_VAR);
        text.push_str("` to a token the control plane accepts");
    }
    if status == 503 && kind == Some(UNCONFIRMED) {
        text.push_str("\nthe write may have been applied: read the state before repeating it");
    }
    text
}

impl CtlError {
    /// The error an answer with an error status is: its problem, or the answer whole where it is none.
    pub(crate) fn from_answer(status: u16, body: &Value) -> Self {
        let text = |name: &str| body.get(name).and_then(Value::as_str).map(str::to_owned);
        match text("title") {
            Some(title) => Self::Problem {
                status,
                title,
                detail: text("detail"),
                kind: text("type"),
            },
            None => Self::Unexpected {
                status,
                body: terminal::json_text(body, false),
            },
        }
    }

    /// What the process leaves with.
    pub(crate) fn exit(&self) -> Exit {
        match self {
            Self::BulkInterrupted { cause, .. } => cause.exit(),
            Self::Problem {
                status: 503,
                kind: Some(kind),
                ..
            } if kind == UNCONFIRMED => Exit::Unconfirmed,
            Self::NoServer
            | Self::NoToken
            | Self::Login(_)
            | Self::NothingToAsk
            | Self::NoFilter
            | Self::NoProgress
            | Self::Credentials(_)
            | Self::Client(_)
            | Self::Problem { .. }
            | Self::Unexpected { .. }
            | Self::RepeatedCursor { .. }
            | Self::TooManyPages
            | Self::DotSegment { .. }
            | Self::NoItems { .. } => Exit::Failed,
        }
    }
}

#[cfg(test)]
#[path = "error_test.rs"]
mod error_test;
