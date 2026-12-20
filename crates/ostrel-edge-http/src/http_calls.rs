//! What the HTTP edge answers an accepted call and a call resource with: it waits for the call on the waits the
//! node hands it, reads the call through the node's use cases, and tells its result in the revision the call
//! ran under, which it never holds: the node hands it a function that reads that revision.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use axum::body::Body;
use axum::http::header::{CONTENT_TYPE, LOCATION};
use axum::http::{HeaderValue, StatusCode};
use axum::response::Response;
use ostrel_config::ListenerConfig;
use ostrel_core::attachments::{Attachment, CallRefused, Finished, Waiting};
use ostrel_core::call_log::CallLogContext;
use ostrel_core::call_revision::{CallTelling, RevisionUnread};
use ostrel_core::call_use_cases::CallUseCases;
use ostrel_core::drain::DrainSignal;
use ostrel_core::waits::Wait;
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    BranchResult, CallState, CallStatus, Final, Outcome, OutcomeCode,
};
use prost::Message as _;
use serde_json::json;
use tracing::Instrument as _;

use crate::call_document::{
    DocumentRefused, answer_needs_telling, app_error_payload, branches_document, broadcast_document,
};
use crate::edge::{AcceptedCall, CallResponses, ResourceRequest, Served};
use crate::negotiation::ResponseForm;
use crate::prefer::{Prefer, applied_respond_async};
use crate::status::{
    DEPRECATION, PREFERENCE_APPLIED, PROTOBUF, ProblemExtras, problem, set_call_id_header,
    set_outcome_headers, untold_result_outcome,
};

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
    /// Between the comments that tell an event stream the node is still answering.
    pub keepalive: Wait,
    /// Marks the open watch of a call an event stream follows, where the node announces its waits.
    pub call_watch: Option<Wait>,
}

/// How long the call answers wait.
#[derive(Debug, Clone)]
pub struct HttpCallsSettings {
    /// The longest a synchronous request waits for its call (`http.max_sync_wait`).
    pub max_sync_wait: Duration,
    /// How often a call resource that is waited on is read again when nothing told the node it changed
    /// (`housekeeping.poll_interval`).
    pub poll_interval: Duration,
    /// How often an event stream that has nothing to say is told the node is still answering
    /// (`http.sse_keepalive_interval`).
    pub sse_keepalive_interval: Duration,
    /// The user attributes a log line of a call carries (`observability.log_user_attributes`).
    pub logged_user_attributes: Vec<String>,
}

/// The answers of the HTTP edge of one listener.
#[derive(Clone)]
pub struct HttpCalls {
    pub(crate) calls: CallUseCases,
    pub(crate) listener: ListenerConfig,
    pub(crate) telling: ReadTelling,
    pub(crate) waits: HttpWaits,
    pub(crate) settings: HttpCallsSettings,
    pub(crate) drain: DrainSignal,
}

impl HttpCalls {
    pub fn new(
        calls: CallUseCases,
        listener: ListenerConfig,
        telling: ReadTelling,
        waits: HttpWaits,
        settings: HttpCallsSettings,
        drain: DrainSignal,
    ) -> Self {
        Self {
            calls,
            listener,
            telling,
            waits,
            settings,
            drain,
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
pub(crate) struct Unread;

/// What waiting for a call came to.
enum Awaited {
    Finished(Box<Finished>),
    Refused(CallRefused),
    /// The call was still going on when the request stopped waiting.
    Pending,
}

impl HttpCalls {
    async fn respond_to(&self, call: AcceptedCall) -> Response {
        let AcceptedCall {
            caller,
            admitted,
            response_form,
            headers,
            event_stream,
        } = call;
        let context = CallLogContext::of_admitted(&admitted)
            .caller(&caller)
            .user_attributes(&caller.user, &self.settings.logged_user_attributes);
        let mut response = async {
            match (response_form, Prefer::of(&headers).respond_async) {
                (ResponseForm::EventStream, _) => {
                    self.follow_accepted(caller, &admitted, context.span(), event_stream)
                        .await
                }
                (form @ (ResponseForm::Json | ResponseForm::Protobuf), true) => accepted(
                    admitted.call_id,
                    form,
                    Some(CallState::Queued),
                    Some(applied_respond_async()),
                ),
                (form @ (ResponseForm::Json | ResponseForm::Protobuf), false) => {
                    match self.await_call(&admitted).await {
                        Awaited::Finished(finished) => {
                            self.finished_response(&admitted, form, *finished).await
                        }
                        Awaited::Refused(refused) => refused_response(&refused),
                        Awaited::Pending => accepted(admitted.call_id, form, None, None),
                    }
                }
            }
        }
        .instrument(context.span())
        .await;
        if admitted.deprecated {
            response
                .headers_mut()
                .insert(DEPRECATION, HeaderValue::from_static("true"));
        }
        response
    }

    /// Waits for the call until it ends, `max_sync_wait` has passed or the node drains, then looks at it once more, so that a
    /// call that ended as the wait ran out is answered and not told to be read. The attachment ends at the
    /// call's own deadline by itself.
    async fn await_call(&self, admitted: &ostrel_core::admission::AdmittedCall) -> Awaited {
        let call_id = admitted.call_id;
        let mut hold = self
            .waits
            .hold
            .for_instance(call_id)
            .sleep(self.settings.max_sync_wait);
        let attachment = Attachment::of_caller(admitted);
        let mut drain = self.drain.clone();
        tokio::select! {
            awaited = self.read_until_answered(attachment.clone()) => awaited,
            () = &mut hold => self.read_once(attachment).await,
            () = drain.drained() => self.read_once(attachment).await,
        }
    }

    /// Reads the call once, for a wait that ends before the call does.
    async fn read_once(&self, attachment: Attachment) -> Awaited {
        match (self.calls.poll)(attachment).await {
            Ok(Waiting::Answered(finished)) => Awaited::Finished(Box::new(finished)),
            Err(refused) => Awaited::Refused(refused),
            Ok(Waiting::Poll { .. }) => Awaited::Pending,
        }
    }

    async fn read_until_answered(&self, attachment: Attachment) -> Awaited {
        let call_id = attachment.call_id();
        let mut watch = (self.calls.watch)(call_id).await;
        let poll = self.waits.poll.for_instance(call_id);
        loop {
            match (self.calls.poll)(attachment.clone()).await {
                Ok(Waiting::Answered(finished)) => return Awaited::Finished(Box::new(finished)),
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
                tracing::warn!(reason = %refused, "the result of a call cannot be told");
                internal_response(&outcome)
            }
        }
    }

    /// The revision of a call, or nothing: the caller answers `INTERNAL`, and the reason stays on the node.
    pub(crate) async fn read_telling(&self, of: TellingOf) -> Result<CallTelling, Unread> {
        (self.telling)(of.clone()).await.map_err(|unread| {
            tracing::warn!(of = ?of, reason = %unread, "the revision a call ran under cannot be read");
            Unread
        })
    }
}

/// Whether the answer to a finished call is told in the revision it ran under. A body in protobuf of a call
/// that ended `OK` is the response bytes as they are; every other answer is a JSON document.
fn needs_telling(outcome: &Outcome, branches: &[BranchResult], form: ResponseForm) -> bool {
    let json_document = form == ResponseForm::Json || outcome.code() != OutcomeCode::Ok;
    json_document && answer_needs_telling(Some(outcome), true, branches)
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
                .map(|error| app_error_payload(error, telling))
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
        (ResponseForm::Json, true) => match telling {
            Some(telling) => ("application/json", telling.result_json(response)?),
            None => return Err(DocumentRefused::NoTelling),
        },
        (ResponseForm::Json, false) => match telling {
            Some(telling) => (
                "application/json",
                broadcast_document(outcome, branches, telling)?
                    .to_string()
                    .into_bytes(),
            ),
            None => return Err(DocumentRefused::NoTelling),
        },
    };
    let mut answered = Response::new(Body::from(body));
    let headers = answered.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    set_outcome_headers(headers, outcome);
    Ok(answered)
}

/// The answer to a call whose result the node cannot tell: not `200` with no result, which a caller would read
/// as a call that produced none.
fn internal_response(ended: &Outcome) -> Response {
    problem(
        &untold_result_outcome(Some(ended)),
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
    set_call_id_header(headers, call_id);
    if let Some(applied) = applied {
        headers.insert(PREFERENCE_APPLIED, HeaderValue::from_static(applied));
    }
    response
}

#[cfg(test)]
#[path = "http_calls_test.rs"]
mod http_calls_test;
