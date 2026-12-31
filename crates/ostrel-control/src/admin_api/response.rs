//! The bodies the Admin API answers with: the report of a check or push, and the problem+json errors.

use axum::Json;
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use ostrel_registry::pipeline::{
    CheckReport, ContractProblem, PipelineError, PipelineErrorKind, PushReport,
};
use serde::Serialize;

use super::query::QueryError;
use super::reads::ReadError;
use super::request::UploadError;
use super::writes::WriteError;

pub(super) const PROBLEM_JSON: &str = "application/problem+json";

/// The problem type of a request the Admin API cannot authenticate.
pub(super) const UNAUTHORIZED: &str = "urn:ostrel:control:unauthorized";
/// The problem type of a request the principal may not make.
pub(super) const FORBIDDEN: &str = "urn:ostrel:control:forbidden";
/// The problem type of a source that sent more refused credentials than it may.
pub(super) const RATE_LIMITED: &str = "urn:ostrel:control:rate-limited";
/// The problem type of a request the Admin API cannot read.
pub(super) const BAD_REQUEST: &str = "urn:ostrel:control:bad-request";
/// The problem type of a request for a path the Admin API does not serve.
pub(super) const NOT_FOUND: &str = "urn:ostrel:control:not-found";
/// The problem type of a request the Admin API serves with another method.
pub(super) const METHOD_NOT_ALLOWED: &str = "urn:ostrel:control:method-not-allowed";
/// The problem type of a request whose body is larger than the Admin API accepts.
pub(super) const PAYLOAD_TOO_LARGE: &str = "urn:ostrel:control:payload-too-large";
/// The problem type of a request whose content type the Admin API does not read.
pub(super) const UNSUPPORTED_MEDIA_TYPE: &str = "urn:ostrel:control:unsupported-media-type";
/// The problem type of a contract the registry rejects.
pub(super) const CONTRACT_REJECTED: &str = "urn:ostrel:control:contract-rejected";
/// The problem type of a push that lost the race against another push.
pub(super) const CONFLICT: &str = "urn:ostrel:control:conflict";
/// The problem type of a request the Backend could not answer.
pub(super) const UNAVAILABLE: &str = "urn:ostrel:control:unavailable";
/// The problem type of a write the Backend may have applied.
pub(super) const UNCONFIRMED: &str = "urn:ostrel:control:unconfirmed";
/// The problem type of a request that failed for a reason the Admin API does not expose.
pub(super) const INTERNAL: &str = "urn:ostrel:control:internal";

/// One error or warning of a check or push: the element path, the wire code and the message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct ProblemBody {
    pub path: String,
    pub code: String,
    pub message: String,
}

impl From<&ContractProblem> for ProblemBody {
    fn from(problem: &ContractProblem) -> Self {
        Self {
            path: problem.path.clone(),
            code: problem.code.to_owned(),
            message: problem.message.clone(),
        }
    }
}

/// The report of a check or a push.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct ContractResponse {
    pub ok: bool,
    /// The revision a push wrote; a check writes none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<u32>,
    pub content_hash: String,
    pub errors: Vec<ProblemBody>,
    pub warnings: Vec<ProblemBody>,
    pub diff_summary: String,
}

impl ContractResponse {
    /// The report of a contract that passed every check.
    pub(super) fn checked(report: &CheckReport) -> Self {
        Self {
            ok: true,
            revision: None,
            content_hash: report.content_hash.as_str().to_owned(),
            errors: Vec::new(),
            warnings: report
                .warning_problems()
                .iter()
                .map(ProblemBody::from)
                .collect(),
            diff_summary: report.change_summary(),
        }
    }

    /// The report of a push that wrote a revision.
    pub(super) fn pushed(report: &PushReport) -> Self {
        Self {
            ok: true,
            revision: Some(report.revision.get()),
            content_hash: report.checked.content_hash.as_str().to_owned(),
            errors: Vec::new(),
            warnings: report
                .checked
                .warning_problems()
                .iter()
                .map(ProblemBody::from)
                .collect(),
            diff_summary: report.checked.change_summary(),
        }
    }
}

/// A problem+json answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct ProblemResponse {
    #[serde(rename = "type")]
    pub kind: String,
    pub title: String,
    pub status: u16,
    pub detail: String,
    pub ok: bool,
    pub errors: Vec<ProblemBody>,
    pub warnings: Vec<ProblemBody>,
}

impl ProblemResponse {
    /// A problem without errors or warnings of its own.
    pub(super) fn new(kind: &str, title: &str, status: StatusCode, detail: String) -> Self {
        Self {
            kind: kind.to_owned(),
            title: title.to_owned(),
            status: status.as_u16(),
            detail,
            ok: false,
            errors: Vec::new(),
            warnings: Vec::new(),
        }
    }

    /// The same problem, with the errors and warnings the pipeline found.
    pub(super) fn with_problems(
        mut self,
        errors: Vec<ProblemBody>,
        warnings: Vec<ProblemBody>,
    ) -> Self {
        self.errors = errors;
        self.warnings = warnings;
        self
    }
}

impl IntoResponse for ProblemResponse {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let mut response = (status, Json(self)).into_response();
        response
            .headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static(PROBLEM_JSON));
        response
    }
}

/// The problem a failure of the given kind answers with.
pub(super) fn problem_for_kind(kind: PipelineErrorKind, detail: String) -> ProblemResponse {
    match kind {
        PipelineErrorKind::Rejected => ProblemResponse::new(
            CONTRACT_REJECTED,
            "Contract rejected",
            StatusCode::UNPROCESSABLE_ENTITY,
            detail,
        ),
        PipelineErrorKind::Denied => {
            ProblemResponse::new(FORBIDDEN, "Forbidden", StatusCode::FORBIDDEN, detail)
        }
        PipelineErrorKind::Conflict => {
            ProblemResponse::new(CONFLICT, "Conflict", StatusCode::CONFLICT, detail)
        }
        PipelineErrorKind::Unavailable => ProblemResponse::new(
            UNAVAILABLE,
            "Unavailable",
            StatusCode::SERVICE_UNAVAILABLE,
            detail,
        ),
        PipelineErrorKind::Internal => ProblemResponse::new(
            INTERNAL,
            "Internal error",
            StatusCode::INTERNAL_SERVER_ERROR,
            detail,
        ),
    }
}

/// The problem the Admin API answers a refused upload with.
pub(super) fn upload_problem(error: &UploadError) -> ProblemResponse {
    let (kind, title, status) = match error {
        UploadError::UnsupportedMediaType { .. } => (
            UNSUPPORTED_MEDIA_TYPE,
            "Unsupported media type",
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ),
        UploadError::PayloadTooLarge { .. } => (
            PAYLOAD_TOO_LARGE,
            "Payload too large",
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
        UploadError::InvalidJson { .. }
        | UploadError::MissingField { .. }
        | UploadError::UnknownField { .. }
        | UploadError::RepeatedField { .. }
        | UploadError::InvalidField { .. }
        | UploadError::InvalidBase64
        | UploadError::MalformedMultipart { .. }
        | UploadError::UnreadableBody => (BAD_REQUEST, "Bad request", StatusCode::BAD_REQUEST),
    };
    ProblemResponse::new(kind, title, status, error.to_string())
}

/// The problem the Admin API answers a malformed query with.
pub(super) fn query_problem(error: &QueryError) -> ProblemResponse {
    ProblemResponse::new(
        BAD_REQUEST,
        "Bad request",
        StatusCode::BAD_REQUEST,
        error.to_string(),
    )
}

/// The problem the Admin API answers a request for something it does not hold.
pub(super) fn missing(detail: &str) -> ProblemResponse {
    ProblemResponse::new(
        NOT_FOUND,
        "Not found",
        StatusCode::NOT_FOUND,
        detail.to_owned(),
    )
}

/// The problem the Admin API answers a request whose body it cannot act on.
pub(super) fn bad_request(detail: String) -> ProblemResponse {
    ProblemResponse::new(BAD_REQUEST, "Bad request", StatusCode::BAD_REQUEST, detail)
}

/// The problem the Admin API answers a request whose body is not sent as JSON.
pub(super) fn unsupported_media_type(detail: String) -> ProblemResponse {
    ProblemResponse::new(
        UNSUPPORTED_MEDIA_TYPE,
        "Unsupported media type",
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        detail,
    )
}

/// The problem the Admin API answers a request whose body is larger than it reads.
pub(super) fn payload_too_large(detail: String) -> ProblemResponse {
    ProblemResponse::new(
        PAYLOAD_TOO_LARGE,
        "Payload too large",
        StatusCode::PAYLOAD_TOO_LARGE,
        detail,
    )
}

/// The problem the Admin API answers a write that failed with.
pub(super) fn write_problem(error: &WriteError) -> ProblemResponse {
    let detail = error.to_string();
    match error {
        WriteError::Unavailable(_) => ProblemResponse::new(
            UNAVAILABLE,
            "Unavailable",
            StatusCode::SERVICE_UNAVAILABLE,
            detail,
        ),
        WriteError::Unconfirmed(_) => ProblemResponse::new(
            UNCONFIRMED,
            "Unconfirmed",
            StatusCode::SERVICE_UNAVAILABLE,
            detail,
        ),
        WriteError::Invalid(_) => {
            ProblemResponse::new(BAD_REQUEST, "Bad request", StatusCode::BAD_REQUEST, detail)
        }
        WriteError::Internal(_) => ProblemResponse::new(
            INTERNAL,
            "Internal error",
            StatusCode::INTERNAL_SERVER_ERROR,
            detail,
        ),
    }
}

/// The problem the Admin API answers a read that failed with.
pub(super) fn read_problem(error: &ReadError) -> ProblemResponse {
    let detail = error.to_string();
    match error {
        ReadError::Invalid(_) => {
            ProblemResponse::new(BAD_REQUEST, "Bad request", StatusCode::BAD_REQUEST, detail)
        }
        ReadError::Conflict(_) => {
            ProblemResponse::new(CONFLICT, "Conflict", StatusCode::CONFLICT, detail)
        }
        ReadError::Unavailable(_) => ProblemResponse::new(
            UNAVAILABLE,
            "Unavailable",
            StatusCode::SERVICE_UNAVAILABLE,
            detail,
        ),
        ReadError::Internal(_) => ProblemResponse::new(
            INTERNAL,
            "Internal error",
            StatusCode::INTERNAL_SERVER_ERROR,
            detail,
        ),
    }
}

/// What a failed check or push answers with.
pub(super) struct PipelineFailure {
    pub problem: ProblemResponse,
    /// The message the audit log names.
    pub detail: String,
    pub ownership_denied: bool,
}

/// What a failed check or push answers with, and what the audit log names.
pub(super) fn pipeline_failure(error: &PipelineError, package: &str) -> PipelineFailure {
    let errors: Vec<ProblemBody> = error
        .problems(package)
        .iter()
        .map(ProblemBody::from)
        .collect();
    let warnings: Vec<ProblemBody> = error.warnings().iter().map(ProblemBody::from).collect();
    let detail = error.to_string();
    let problem = problem_for_kind(error.kind(), detail.clone());
    PipelineFailure {
        problem: problem.with_problems(errors, warnings),
        detail,
        ownership_denied: error.kind() == PipelineErrorKind::Denied,
    }
}

#[cfg(test)]
#[path = "response_test.rs"]
mod response_test;
