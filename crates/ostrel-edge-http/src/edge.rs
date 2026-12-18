//! The HTTP edge of the call API: every request of `/v1`, from the path to the answer.
//!
//! The order of a request is fixed and each step refuses before the next one reads more of the request: a
//! preflight is answered before anything is judged, the caller is identified before the content type or the body
//! is read, and the body is read only once the media types are served. What an accepted call is answered with is
//! the [`CallResponses`] seam, which waits for the call.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::header::{ALLOW, AUTHORIZATION, CONTENT_TYPE};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue};
use axum::response::Response;
use ostrel_core::admission::authentication::{CallerAuthentication, bearer_of};
use ostrel_core::admission::caller::Caller;
use ostrel_core::admission::rejection::{AdmissionError, CredentialCarrier, Rejection};
use ostrel_core::admission::{AdmissionRequest, AdmittedCall};
use ostrel_core::call_use_cases::Admit;
use ostrel_core::capabilities::StreamsCapability;
use ostrel_core::waits::Wait;
use ostrel_proto::detail_code::{ACCEPT_UNSUPPORTED, METHOD_NOT_ALLOWED};
use ostrel_proto::identifiers::NodeId;
use ostrel_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode, RejectReason};

pub use crate::event_streams::EventStreamSlot;

use crate::body::{BodyRefusal, read_body};
use crate::cors::Cors;
use crate::event_streams::{EventStreamParty, EventStreamSlots, peer_ip};
use crate::negotiation::{ResponseForm, accepts_event_stream, request_form, response_form};
use crate::request_headers::{HeaderRefusal, call_headers, on_behalf_of, once};
use crate::route::{Route, RouteError, route_of};
use crate::status::{ProblemExtras, problem};

/// What the answer to a request that is still being served is.
pub type Served = Pin<Box<dyn Future<Output = Response> + Send>>;

/// A call the node admitted for an HTTP caller, with what its answer depends on.
pub struct AcceptedCall {
    pub caller: Caller,
    pub admitted: AdmittedCall,
    pub response_form: ResponseForm,
    pub headers: HeaderMap,
    /// The event stream the caller holds for this call, where it asked for one.
    pub event_stream: Option<EventStreamSlot>,
}

/// A request of a call resource, from a caller the edge identified.
pub struct ResourceRequest {
    pub route: Route,
    pub caller: Caller,
    pub headers: HeaderMap,
    pub body: Bytes,
    /// The event stream the caller holds for this request, where it asks to follow a call.
    pub event_stream: Option<EventStreamSlot>,
}

/// What the edge leaves to the part that waits for a call and reads the calls the node holds.
pub trait CallResponses: Send + Sync {
    /// The answer to a call that was just admitted.
    fn respond(&self, call: AcceptedCall) -> Served;

    /// The answer to a request of a call resource, or of the cancel of a call by key.
    fn resource(&self, request: ResourceRequest) -> Served;
}

/// How an edge is set up on one listener.
#[derive(Clone)]
pub struct EdgeSettings {
    pub node_id: NodeId,
    /// The most bytes a request body may have, before the op's own limit is applied to what it transcodes to.
    pub max_body_bytes: usize,
    /// The prefixes of the headers that are custom metadata.
    pub allowed_prefixes: Vec<String>,
    pub cors: Option<Cors>,
    /// The most event streams one user may hold open (`http.max_event_streams_per_user`).
    pub max_event_streams_per_user: usize,
    /// The longest a request body may take to arrive (`http.body_read_timeout`).
    pub body_read_timeout: Duration,
    /// What a request body waits for its time on, which is the node's clock.
    pub body_read: Wait,
}

/// The HTTP edge of one listener.
#[derive(Clone)]
pub struct HttpEdge {
    admit: Admit,
    authentication: CallerAuthentication,
    settings: EdgeSettings,
    responses: Arc<dyn CallResponses>,
    event_streams: EventStreamSlots,
}

impl HttpEdge {
    pub fn new(
        admit: Admit,
        authentication: CallerAuthentication,
        settings: EdgeSettings,
        responses: Arc<dyn CallResponses>,
    ) -> Self {
        Self {
            admit,
            authentication,
            event_streams: EventStreamSlots::new(settings.max_event_streams_per_user),
            settings,
            responses,
        }
    }

    /// The router that serves every request of the listener.
    pub fn router(self) -> Router {
        Router::new().fallback(serve).with_state(self)
    }

    async fn answer(&self, request: Request) -> Response {
        let (parts, body) = request.into_parts();
        if let Some(cors) = &self.settings.cors
            && let Some(preflight) = cors.preflight(&parts.method, &parts.headers)
        {
            return preflight;
        }
        let mut response = self.answer_call_request(&parts, body).await;
        if let Some(cors) = &self.settings.cors {
            cors.decorate(&parts.headers, &mut response);
        }
        response
    }

    async fn answer_call_request(&self, parts: &Parts, body: Body) -> Response {
        let (method, path, headers) = (&parts.method, parts.uri.path(), &parts.headers);
        let route = match route_of(method, path) {
            Ok(route) => route,
            Err(RouteError::NotFound) => {
                return refusal(RejectReason::NotFound, "", "no such route");
            }
            Err(RouteError::MethodNotAllowed { allow }) => {
                let mut response = refusal(
                    RejectReason::Unsupported,
                    METHOD_NOT_ALLOWED,
                    "the route does not take this method",
                );
                if let Ok(allow) = HeaderValue::from_str(allow.as_str()) {
                    response.headers_mut().insert(ALLOW, allow);
                }
                return response;
            }
        };
        let identity = match self.identify(headers).await {
            Ok(identity) => identity,
            Err(refused) => return refused,
        };
        let holder = EventStreamParty::of(
            &identity.caller,
            identity.client_token.is_some(),
            peer_ip(&parts.extensions),
        );
        match route {
            Route::Invoke { op } => self.invoke(op, identity, holder, headers, body).await,
            Route::CancelByKey { .. }
            | Route::Call { .. }
            | Route::CancelCall { .. }
            | Route::CallEvents { .. } => {
                let event_stream =
                    if matches!(route, Route::CallEvents { .. }) && accepts_event_stream(headers) {
                        match self.event_streams.open(holder) {
                            Some(slot) => Some(slot),
                            None => return event_streams_full(),
                        }
                    } else {
                        None
                    };
                let body = match self.read_body(body).await {
                    Ok(body) => body,
                    Err(refused) => return unread(refused),
                };
                self.responses
                    .resource(ResourceRequest {
                        route,
                        caller: identity.caller,
                        headers: headers.clone(),
                        body,
                        event_stream,
                    })
                    .await
            }
        }
    }

    /// Who the request comes from, judged from its credentials alone. On a listener that requires client auth the
    /// `Authorization` header carries the client's access token and `Ostrel-On-Behalf-Of` the user's; on one
    /// that does not, `Authorization` carries the user's token and the client is anonymous. A credential header
    /// that is wrong refuses the request on every route: it is never read as no credential, which would serve
    /// the request with less than the caller sent.
    async fn identify(&self, headers: &HeaderMap) -> Result<Identity, Response> {
        let authorization =
            match once(headers, &AUTHORIZATION).map_err(|refused| invalid(&refused))? {
                None => None,
                Some(value) => Some(value.to_str().map_err(|_not_text| {
                    rejected(
                        self.authentication
                            .counted_refusal(Rejection::AuthorizationNotText),
                    )
                })?),
            };
        if self.authentication.listener().require_client_auth {
            let authenticated = self
                .authentication
                .authenticate(authorization)
                .map_err(rejected)?;
            let user_token = on_behalf_of(headers)
                .map_err(|refused| invalid(&refused))?
                .unwrap_or_default();
            let caller = self
                .authentication
                .party(&authenticated, &user_token)
                .await
                .map_err(rejected)?;
            return Ok(Identity {
                caller,
                client_token: authenticated.client_token().map(str::to_owned),
                user_token: Some(user_token).filter(|token| !token.is_empty()),
            });
        }
        let user_token = match authorization {
            None => String::new(),
            Some(credential) => bearer_of(credential)
                .ok_or_else(|| {
                    rejected(
                        self.authentication
                            .counted_refusal(Rejection::AuthorizationNotABearerToken),
                    )
                })?
                .to_owned(),
        };
        let authenticated = self.authentication.authenticate(None).map_err(rejected)?;
        let caller = self
            .authentication
            .party(&authenticated, &user_token)
            .await
            .map_err(rejected)?;
        Ok(Identity {
            caller,
            client_token: None,
            user_token: Some(user_token).filter(|token| !token.is_empty()),
        })
    }

    async fn read_body(&self, body: Body) -> Result<Bytes, BodyRefusal> {
        let timeout = self
            .settings
            .body_read
            .sleep(self.settings.body_read_timeout);
        read_body(body, self.settings.max_body_bytes, timeout).await
    }

    async fn invoke(
        &self,
        op: String,
        identity: Identity,
        holder: EventStreamParty,
        headers: &HeaderMap,
        body: Body,
    ) -> Response {
        if let Err(refused) = once(headers, &CONTENT_TYPE) {
            return invalid(&refused);
        }
        let payload_form = match request_form(headers) {
            Ok(form) => form,
            Err(refused) => {
                return refusal(
                    RejectReason::Unsupported,
                    refused.detail_code(),
                    &refused.to_string(),
                );
            }
        };
        let response_form = match response_form(headers, payload_form) {
            Ok(form) => form,
            Err(refused) => {
                return refusal(
                    RejectReason::Unsupported,
                    refused.detail_code(),
                    &refused.to_string(),
                );
            }
        };
        let call_headers = match call_headers(headers, &self.settings.allowed_prefixes) {
            Ok(call_headers) => call_headers,
            Err(refused) => return invalid(&refused),
        };
        let event_stream = if response_form == ResponseForm::EventStream {
            match self.event_streams.open(holder) {
                Some(slot) => Some(slot),
                None => return event_streams_full(),
            }
        } else {
            None
        };
        let payload = match self.read_body(body).await {
            Ok(payload) => payload,
            Err(refused) => return unread(refused),
        };
        let request = AdmissionRequest {
            op,
            listener: self.authentication.listener().clone(),
            client_token: identity.client_token,
            user_token: identity.user_token,
            payload: Some(payload.to_vec()),
            payload_form,
            type_name: None,
            metadata: call_headers.metadata,
            options: call_headers.options,
            node_id: self.settings.node_id,
            trace: call_headers.trace,
            streams: StreamsCapability::listed_if(response_form == ResponseForm::EventStream),
            identified: Some(identity.caller.clone()),
        };
        match (self.admit)(request).await {
            Err(refused) => told(&refused),
            Ok((caller, admitted)) => {
                self.responses
                    .respond(AcceptedCall {
                        caller,
                        admitted,
                        response_form,
                        headers: headers.clone(),
                        event_stream,
                    })
                    .await
            }
        }
    }
}

/// Who a request is, as its credentials say.
struct Identity {
    caller: Caller,
    client_token: Option<String>,
    user_token: Option<String>,
}

async fn serve(State(edge): State<HttpEdge>, request: Request) -> Response {
    edge.answer(request).await
}

/// The problem response of a header the request got wrong.
fn invalid(refused: &HeaderRefusal) -> Response {
    refusal(RejectReason::InvalidArgument, "", &refused.to_string())
}

fn rejected(rejection: Rejection) -> Response {
    told(&AdmissionError::from(rejection))
}

/// The problem response of a refusal of the admission, in the words of an HTTP caller.
fn told(refused: &AdmissionError) -> Response {
    problem(&outcome_of(refused), &ProblemExtras::default())
}

/// The outcome a refusal of the admission ends the call with, as an HTTP caller is told it. A caller of the
/// HTTP edge lists the streams capability by asking for an event stream, so that is what a refusal of a
/// streaming op it did not ask for tells it to do.
fn outcome_of(refused: &AdmissionError) -> Outcome {
    let mut outcome = refused.outcome_via(CredentialCarrier::Header);
    if matches!(
        refused,
        AdmissionError::Rejected(Rejection::StreamsNotListed(_))
    ) {
        ACCEPT_UNSUPPORTED.clone_into(&mut outcome.detail_code);
        "the op streams its result: ask for text/event-stream".clone_into(&mut outcome.detail);
    }
    outcome
}

/// A refusal the edge makes before any call exists.
pub(crate) fn refusal(reason: RejectReason, detail_code: &str, detail: &str) -> Response {
    problem(
        &Outcome {
            code: OutcomeCode::Rejected.into(),
            executed: Executed::No.into(),
            reject_reason: reason.into(),
            detail: detail.to_owned(),
            detail_code: detail_code.to_owned(),
            ..Outcome::default()
        },
        &ProblemExtras::default(),
    )
}

/// The answer to a user that holds the most event streams the listener lets it hold.
fn event_streams_full() -> Response {
    problem(
        &Outcome {
            code: OutcomeCode::Throttled.into(),
            executed: Executed::No.into(),
            detail: "the user already holds the most event streams this listener allows".to_owned(),
            retry_after: Some(prost_types::Duration {
                seconds: 1,
                nanos: 0,
            }),
            ..Outcome::default()
        },
        &ProblemExtras::default(),
    )
}

/// The answer to a body that was not read to its end, which says whether the caller sent too much or did not
/// finish sending.
fn unread(refused: BodyRefusal) -> Response {
    match refused {
        BodyRefusal::OverTheLimit => refusal(
            RejectReason::PayloadTooLarge,
            "",
            "the request body is over the limit of the listener",
        ),
        BodyRefusal::Unreadable => refusal(
            RejectReason::InvalidArgument,
            "",
            "the request body could not be read",
        ),
        BodyRefusal::TooSlow => refusal(
            RejectReason::InvalidArgument,
            "",
            "the request body did not arrive within the body read timeout of the listener",
        ),
    }
}

#[cfg(test)]
#[path = "edge_test.rs"]
mod edge_test;
