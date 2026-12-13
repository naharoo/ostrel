//! What the HTTP edge answers an accepted call and a call resource with: it waits for the call on the waits the
//! node hands it, reads the call through the node's use cases, and tells its result in the revision the call
//! ran under, which it never holds: the node hands it a function that reads that revision.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use axum::body::Body;
use axum::http::header::{CONTENT_TYPE, LOCATION};
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::response::Response;
use ostrel_config::ListenerConfig;
use ostrel_core::attachments::{Attachment, CallRefused, Finished, Waiting};
use ostrel_core::call_revision::{CallTelling, RevisionUnread};
use ostrel_core::call_use_cases::CallUseCases;
use ostrel_core::waits::Wait;
use ostrel_proto::detail_code::ACCEPT_UNSUPPORTED;
use ostrel_proto::identifiers::{CallId, OpId};
use ostrel_proto::ostrel::gateway::v1::{
    BranchResult, CallState, CallStatus, Final, Outcome, OutcomeCode, RejectReason,
};
use prost::Message as _;
use serde_json::{Value, json};

use crate::call_document::{DocumentRefused, branches_document, broadcast_document};
use crate::edge::{AcceptedCall, CallResponses, ResourceRequest, Served, refusal};
use crate::negotiation::ResponseForm;
use crate::prefer::{Prefer, applied_respond_async};
use crate::status::{ProblemExtras, problem, set_outcome_headers};

const DEPRECATION: HeaderName = HeaderName::from_static("deprecation");
const PREFERENCE_APPLIED: HeaderName = HeaderName::from_static("preference-applied");
const PROTOBUF: &str = "application/x-protobuf";

/// What the revision a call ran under is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TellingOf {
    /// The revision the record of the call says it ran under.
    Call(CallId),
    /// `revision` of the contract that declares `op`, for a call that was just admitted.
    Op { op: OpId, revision: u32 },
}

/// What a read of the revision of a call answers.
pub type Telling = Pin<Box<dyn Future<Output = Result<CallTelling, RevisionUnread>> + Send>>;

/// Reads the revision a call ran under, which is never the latest in its place. The composition root binds it to
/// the node's Backend and registry.
pub type ReadTelling = std::sync::Arc<dyn Fn(TellingOf) -> Telling + Send + Sync>;

/// The waits of the call answers, on the clock the node keeps its time by.
#[derive(Clone)]
pub struct HttpWaits {
    /// Between the reads of a call that said when to look again, and of a call resource that is waited on.
    pub poll: Wait,
    /// How long a request waits for its call or for its call resource to change.
    pub hold: Wait,
}

/// How long the call answers wait.
#[derive(Debug, Clone, Copy)]
pub struct HttpCallsSettings {
    /// The longest a synchronous request waits for its call (`http.max_sync_wait`).
    pub max_sync_wait: Duration,
    /// How often a call resource that is waited on is read again when nothing told the node it changed
    /// (`housekeeping.poll_interval`).
    pub poll_interval: Duration,
}

/// The answers of the HTTP edge of one listener.
#[derive(Clone)]
pub struct HttpCalls {
    calls: CallUseCases,
    listener: ListenerConfig,
    telling: ReadTelling,
    waits: HttpWaits,
    settings: HttpCallsSettings,
}

impl HttpCalls {
    pub fn new(
        calls: CallUseCases,
        listener: ListenerConfig,
        telling: ReadTelling,
        waits: HttpWaits,
        settings: HttpCallsSettings,
    ) -> Self {
        Self {
            calls,
            listener,
            telling,
            waits,
            settings,
        }
    }
}

impl CallResponses for HttpCalls {
    fn respond(&self, call: AcceptedCall) -> Served {
        let answers = self.clone();
        Box::pin(async move { answers.respond_to(call).await })
    }

    fn resource(&self, request: ResourceRequest) -> Served {
        let answers = self.clone();
        Box::pin(async move { answers.resource_of(request).await })
    }
}

/// The revision a call ran under could not be read, which the node has logged.
struct Unread;

/// What waiting for a call came to.
enum Awaited {
    Finished(Finished),
    Refused(CallRefused),
    /// The call was still going on when the request stopped waiting.
    Pending,
}

impl HttpCalls {
    async fn respond_to(&self, call: AcceptedCall) -> Response {
        let AcceptedCall {
            admitted,
            response_form,
            headers,
            ..
        } = call;
        let mut response = match response_form {
            ResponseForm::EventStream => refusal(
                RejectReason::Unsupported,
                ACCEPT_UNSUPPORTED,
                "this answer is not an event stream: ask for application/json or application/x-protobuf",
            ),
            form if Prefer::of(&headers).respond_async => accepted(
                admitted.call_id,
                form,
                Some(CallState::Queued),
                Some(applied_respond_async()),
            ),
            form => match self.await_call(&admitted).await {
                Awaited::Finished(finished) => {
                    self.finished_response(&admitted, form, finished).await
                }
                Awaited::Refused(refused) => refused_response(&refused),
                Awaited::Pending => accepted(admitted.call_id, form, None, None),
            },
        };
        if admitted.deprecated {
            response
                .headers_mut()
                .insert(DEPRECATION, HeaderValue::from_static("true"));
        }
        response
    }

    /// Waits for the call until it ends or `max_sync_wait` has passed. The attachment ends at the call's own
    /// deadline by itself, and an answer that is ready wins over the end of the wait.
    async fn await_call(&self, admitted: &ostrel_core::admission::AdmittedCall) -> Awaited {
        let call_id = admitted.call_id;
        let mut hold = self
            .waits
            .hold
            .for_instance(call_id)
            .sleep(self.settings.max_sync_wait);
        let attachment = Attachment::of_caller(admitted);
        tokio::select! {
            biased;
            awaited = self.read_until_answered(attachment) => awaited,
            () = &mut hold => Awaited::Pending,
        }
    }

    async fn read_until_answered(&self, attachment: Attachment) -> Awaited {
        let call_id = attachment.call_id();
        let mut watch = (self.calls.watch)(call_id).await;
        let poll = self.waits.poll.for_instance(call_id);
        loop {
            match (self.calls.poll)(attachment.clone()).await {
                Ok(Waiting::Answered(finished)) => return Awaited::Finished(finished),
                Err(refused) => return Awaited::Refused(refused),
                Ok(Waiting::Poll { after }) => {
                    tokio::select! {
                        () = poll.sleep(after) => {}
                        () = watch.changed() => {}
                    }
                }
            }
        }
    }

    async fn finished_response(
        &self,
        admitted: &ostrel_core::admission::AdmittedCall,
        form: ResponseForm,
        finished: Finished,
    ) -> Response {
        let Finished {
            mut outcome,
            response,
            branches,
        } = finished;
        if outcome.call_id.is_empty() {
            outcome.call_id = admitted.call_id.to_string();
        }
        let telling = if needs_telling(&outcome, &branches, form) {
            match self
                .read_telling(TellingOf::Op {
                    op: admitted.op.clone(),
                    revision: admitted.revision,
                })
                .await
            {
                Ok(telling) => Some(telling),
                Err(Unread) => return internal_response(&outcome),
            }
        } else {
            None
        };
        match told_response(&outcome, &response, &branches, form, telling.as_ref()) {
            Ok(response) => response,
            Err(refused) => {
                tracing::warn!(call_id = %admitted.call_id, reason = %refused, "the result of a call cannot be told");
                internal_response(&outcome)
            }
        }
    }

    /// The revision of a call, or nothing: the caller answers `INTERNAL`, and the reason stays on the node.
    async fn read_telling(&self, of: TellingOf) -> Result<CallTelling, Unread> {
        (self.telling)(of.clone()).await.map_err(|unread| {
            tracing::warn!(of = ?of, reason = %unread, "the revision a call ran under cannot be read");
            Unread
        })
    }

    async fn resource_of(&self, request: ResourceRequest) -> Response {
        let _ = (&self.listener, &request);
        refusal(RejectReason::NotFound, "", "no such route")
    }
}

/// Whether the answer to a finished call is told in the revision it ran under.
fn needs_telling(outcome: &Outcome, branches: &[BranchResult], form: ResponseForm) -> bool {
    let branch_told = |branch: &BranchResult| {
        branch
            .outcome
            .as_ref()
            .is_some_and(|ended| ended.code() == OutcomeCode::Ok || ended.app_error.is_some())
    };
    if outcome.code() == OutcomeCode::Ok {
        return form == ResponseForm::Json;
    }
    outcome.app_error.is_some() || branches.iter().any(branch_told)
}

fn told_response(
    outcome: &Outcome,
    response: &[u8],
    branches: &[BranchResult],
    form: ResponseForm,
    telling: Option<&CallTelling>,
) -> Result<Response, DocumentRefused> {
    if outcome.code() != OutcomeCode::Ok {
        let extras = ProblemExtras {
            app_error_payload: outcome
                .app_error
                .as_ref()
                .map(|error| {
                    let telling = telling.ok_or(DocumentRefused::NoTelling)?;
                    let told = telling.declared_error_json(error)?;
                    serde_json::from_slice::<Value>(&told).map_err(|_| DocumentRefused::NoTelling)
                })
                .transpose()?,
            branches: (!branches.is_empty())
                .then(|| branches_document(branches, telling))
                .transpose()?,
        };
        return Ok(problem(outcome, &extras));
    }
    let (content_type, body) = match (form, branches.is_empty()) {
        (ResponseForm::Protobuf | ResponseForm::EventStream, true) => (PROTOBUF, response.to_vec()),
        (ResponseForm::Protobuf | ResponseForm::EventStream, false) => (
            PROTOBUF,
            Final {
                outcome: Some(outcome.clone()),
                payload: Vec::new(),
                branches: branches.to_vec(),
            }
            .encode_to_vec(),
        ),
        (ResponseForm::Json, true) => {
            let telling = telling.ok_or(DocumentRefused::NoTelling)?;
            ("application/json", telling.result_json(response)?)
        }
        (ResponseForm::Json, false) => {
            let telling = telling.ok_or(DocumentRefused::NoTelling)?;
            (
                "application/json",
                broadcast_document(outcome, branches, telling)?
                    .to_string()
                    .into_bytes(),
            )
        }
    };
    let mut answered = Response::new(Body::from(body));
    let headers = answered.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    set_outcome_headers(headers, outcome);
    Ok(answered)
}

/// The answer to a call whose result the node cannot tell: not `200` with no result, which a caller would read
/// as a call that produced none. What the call did is kept as the outcome of the call said it.
fn internal_response(ended: &Outcome) -> Response {
    problem(
        &Outcome {
            code: OutcomeCode::Internal.into(),
            executed: ended.executed,
            attempts: ended.attempts,
            call_id: ended.call_id.clone(),
            detail: "the result of the call cannot be told".to_owned(),
            ..Outcome::default()
        },
        &ProblemExtras::default(),
    )
}

fn refused_response(refused: &CallRefused) -> Response {
    problem(&refused.outcome(), &ProblemExtras::default())
}

/// `202 Accepted` naming where the call is read, which carries the state the call is known to be in.
fn accepted(
    call_id: CallId,
    form: ResponseForm,
    state: Option<CallState>,
    applied: Option<&'static str>,
) -> Response {
    let (content_type, body) = match form {
        ResponseForm::Protobuf | ResponseForm::EventStream => (
            PROTOBUF,
            CallStatus {
                call_id: call_id.to_string(),
                state: state.map_or(0, Into::into),
                ..CallStatus::default()
            }
            .encode_to_vec(),
        ),
        ResponseForm::Json => {
            let mut document = json!({"callId": call_id.to_string()});
            if let (Some(state), Some(members)) = (state, document.as_object_mut()) {
                members.insert("state".to_owned(), json!(state.as_str_name()));
            }
            ("application/json", document.to_string().into_bytes())
        }
    };
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = StatusCode::ACCEPTED;
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    if let Ok(location) = HeaderValue::from_str(&format!("/v1/calls/{call_id}")) {
        headers.insert(LOCATION, location);
    }
    set_outcome_headers(
        headers,
        &Outcome {
            call_id: call_id.to_string(),
            ..Outcome::default()
        },
    );
    headers.remove("ostrel-outcome");
    if let Some(applied) = applied {
        headers.insert(PREFERENCE_APPLIED, HeaderValue::from_static(applied));
    }
    response
}

#[cfg(test)]
#[path = "http_calls_test.rs"]
mod http_calls_test;
