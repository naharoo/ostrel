//! The Gateway service as callers use it: `Invoke`, `Attach`, `Cancel` and `GetCall`.

mod accepted_call;
mod attach;
mod caller_stream;
mod cancel_by_key;
mod invoke;

pub mod authentication;
pub mod call_status;
pub mod frame_stream;
pub mod frames;
pub mod session;
pub mod status;
pub mod user_streams;

#[cfg(test)]
mod handed_waits;
#[cfg(test)]
mod test_support;

use std::sync::Arc;
use std::time::Duration;

use ostrel_core::admission::caller::Caller;
use ostrel_core::admission::rejection::{AdmissionError, Rejection};
use ostrel_core::attachments::CallRefused;
use ostrel_core::cancellation::{CancelReason, CancelResult};
use ostrel_core::capabilities::{STREAMS, StreamsCapability};
use ostrel_core::sdk_support::{SdkSupport, SupportWindow};
use ostrel_core::stop_notices::StopNotices;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::gateway_server::{Gateway, GatewayServer};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AttachClientFrame, CallStatus, CancelRequest, CancelResponse, GetCallRequest,
    InvokeClientFrame, InvokeServerFrame, SessionClientFrame, SessionServerFrame, cancel_request,
};
use ostrel_values::NodeId;
use tonic::metadata::MetadataMap;
use tonic::{Request, Response, Status, Streaming};

use self::accepted_call::{BranchFrames, ProgressFrames};
use self::authentication::{AuthenticatedCaller, CallerAuthentication};
use self::call_status::{call_status, cancel_status};
use self::frame_stream::{FrameStream, single_frame};
use self::frames::{final_outcome, fit_call_status};
use self::session::hello::MetadataSdk;
use self::session::use_cases::ResponderUseCases;
use self::status::{ProtocolViolation, parse_call_id, parse_cancel_reason, rejection_status};
use self::user_streams::{UserStreamSlot, UserStreams};
use ostrel_core::call_use_cases::CallUseCases;
use ostrel_core::drain::DrainSignal;
use ostrel_core::local_seats::LocalSeats;
use ostrel_core::waits::Waits;

/// What one gRPC Listener serves the Gateway service with. The composition root binds each use case to
/// `ostrel-core`, which owns every rule a call passes.
#[derive(Clone)]
pub struct GatewayService {
    pub calls: CallUseCases,
    pub responders: ResponderUseCases,
    pub authentication: CallerAuthentication,
    pub drain: DrainSignal,
    /// The SDKs this release serves, which every RPC of this Listener is asked for.
    pub sdks: SupportWindow,
    /// The node that admits the calls of this Listener.
    pub node_id: NodeId,
    /// How often an open call stream carries a `Keepalive`
    /// (`housekeeping.invoke_keepalive_interval`), so that an SDK behind a proxy that answers the
    /// connection's own pings still notices a node that stopped answering.
    pub keepalive_interval: Duration,
    /// How often an open Session claims the invocations its credits allow
    /// (`housekeeping.poll_interval`), which is what makes a responder with credits prompt without a
    /// notification, and what bounds how long a Session whose access token ran out stays open.
    pub claim_interval: Duration,
    /// The cancels of this node's attempts, which an open Session sends its responder at once instead of with
    /// its next heartbeat answer.
    pub stops: StopNotices,
    /// The waits of the loops of an open stream, on the clock the node keeps its time by.
    pub waits: Waits,
    /// The attributes of a call's user that its log lines carry (`observability.log_user_attributes`).
    pub logged_user_attributes: Vec<String>,
    /// The stream slots each user holds on this Listener of this node.
    pub user_streams: UserStreams,
    /// The seats of this node, one hub for every Listener: each Session takes a seat for each registration it
    /// holds, so that a call the node dispatches for a registration of its own is handed to the Session
    /// without a queue and a claim race.
    pub seats: Arc<LocalSeats>,
}

/// The Gateway service as a gRPC server, which the composition root serves on the Listener's port. It decodes
/// and encodes no message past the Listener's `max_message_bytes`, which bounds every payload a caller sends or
/// reads together with its framing.
pub fn server(service: GatewayService) -> GatewayServer<GatewayService> {
    let largest = usize::try_from(service.authentication.listener().max_message_bytes.bytes())
        .unwrap_or(usize::MAX);
    GatewayServer::new(service)
        .max_decoding_message_size(largest)
        .max_encoding_message_size(largest)
}

impl GatewayService {
    /// The largest message this Listener sends or takes: its `max_message_bytes`.
    pub(crate) fn largest_message(&self) -> usize {
        usize::try_from(self.authentication.listener().max_message_bytes.bytes())
            .unwrap_or(usize::MAX)
    }
}

/// The capability a caller lists to be sent a frame per branch of a Broadcast.
const BROADCAST_CAPABILITY: &str = "broadcast";

/// The capability a caller lists to be sent the latest progress report of its call.
const PROGRESS_CAPABILITY: &str = "progress";

/// The metadata every RPC names the SDK it comes from in.
const SDK: &str = "ostrel-sdk";

/// The SDK the RPC's metadata names, as far as this node can read the value at all.
fn named_sdk(metadata: &MetadataMap) -> Option<&str> {
    metadata
        .get(SDK)
        .and_then(|identification| identification.to_str().ok())
}

impl GatewayService {
    /// Cancels the call by its id and answers where it stands afterwards.
    async fn cancel_call(
        &self,
        party: Caller,
        call_id: CallId,
        reason: CancelReason,
    ) -> Result<CallStatus, Status> {
        let listener = self.authentication.listener().clone();
        match (self.calls.cancel_on)(party.clone(), call_id, reason, listener.clone()).await {
            Ok(CancelResult::Stopping { .. } | CancelResult::Finished { .. }) => cancel_status(
                call_id,
                (self.calls.look_up_after_cancel)(party, call_id, listener).await,
            )
            .map(|status| fit_call_status(status, self.largest_message())),
            Ok(CancelResult::NotFound) => {
                call_status(call_id, Err(CallRefused::NotFound { call_id }), true)
            }
            Err(refused) => call_status(call_id, Err(refused), true),
        }
    }

    /// How this release treats the SDK of the RPC, which the core decides and refuses. A metadata value
    /// this node cannot read names no SDK, which is a release the window cannot be applied to.
    fn sdk(&self, metadata: &MetadataMap) -> Result<SdkSupport, Rejection> {
        self.sdks.admitted(named_sdk(metadata))
    }

    /// The SDK a Session's RPC named, with how this release treats it. A Session reads it twice over: the
    /// window decides whether the Session runs, and the `Hello` must name the same SDK.
    pub(crate) fn metadata_sdk(&self, metadata: &MetadataMap) -> Result<MetadataSdk, Status> {
        let support = self
            .sdk(metadata)
            .map_err(|rejection| rejection_status(&rejection))?;
        Ok(MetadataSdk {
            support,
            named: named_sdk(metadata).and_then(|named| named.parse().ok()),
        })
    }

    /// The stream slot the user of a request holds for the stream it opens, none where the request names no user
    /// the node accepts, or the status that refuses it where the user holds the most streams the Listener allows.
    /// A user token the node refuses holds no slot: the admission that follows refuses it and counts it. A
    /// verified user whose attributes hold no text `subject` holds none either, which the node says.
    pub(crate) async fn hold_user_stream(
        &self,
        authenticated: &AuthenticatedCaller,
        on_behalf_of: &str,
    ) -> Result<Option<UserStreamSlot>, Status> {
        let Some(user) = self
            .authentication
            .user_of(authenticated, on_behalf_of)
            .await
        else {
            return Ok(None);
        };
        let slot = self
            .user_streams
            .open(&user)
            .map_err(|full| Status::resource_exhausted(full.to_string()))?;
        if slot.is_none() {
            tracing::warn!(
                "a verified user token names no text subject, so its streams are not counted against the cap per user: its issuer's mapping gives no `subject`"
            );
        }
        Ok(slot)
    }

    /// The party a request acts for, or the status it is refused with.
    async fn party(
        &self,
        authenticated: &AuthenticatedCaller,
        on_behalf_of: &str,
    ) -> Result<Caller, Status> {
        self.authentication
            .party(authenticated, on_behalf_of)
            .await
            .map_err(|rejection| rejection_status(&rejection))
    }

    /// Whether the caller of the RPC is sent the branches of a Broadcast as they end.
    fn branch_frames(metadata: &MetadataMap) -> BranchFrames {
        if Self::lists(metadata, BROADCAST_CAPABILITY) {
            BranchFrames::Wanted
        } else {
            BranchFrames::Declined
        }
    }

    /// Whether the caller of the RPC is sent the latest progress report of its call.
    fn progress_frames(metadata: &MetadataMap) -> ProgressFrames {
        if Self::lists(metadata, PROGRESS_CAPABILITY) {
            ProgressFrames::Wanted
        } else {
            ProgressFrames::Declined
        }
    }

    /// Whether the caller of the RPC lists the capability that lets it be served a streaming exchange pattern.
    fn streams(metadata: &MetadataMap) -> StreamsCapability {
        StreamsCapability::listed_if(Self::lists(metadata, STREAMS))
    }

    /// Whether the metadata of an RPC lists the capability, the way a caller states what it can read.
    fn lists(metadata: &MetadataMap, capability: &str) -> bool {
        metadata
            .get_all("ostrel-capabilities")
            .iter()
            .filter_map(|listed| listed.to_str().ok())
            .flat_map(|listed| listed.split(','))
            .any(|listed| listed.trim() == capability)
    }
}

#[tonic::async_trait]
impl Gateway for GatewayService {
    type InvokeStream = FrameStream<InvokeServerFrame>;
    type AttachStream = FrameStream<InvokeServerFrame>;
    type SessionStream = FrameStream<SessionServerFrame>;

    async fn invoke(
        &self,
        request: Request<Streaming<InvokeClientFrame>>,
    ) -> Result<Response<Self::InvokeStream>, Status> {
        let (metadata, _extensions, frames) = request.into_parts();
        let authenticated = self.authentication.authenticate(&metadata)?;
        if let Err(rejection) = self.sdk(&metadata) {
            return Ok(Response::new(refused_call(rejection).await));
        }
        let branches = Self::branch_frames(&metadata);
        let stream = invoke::serve(
            self,
            authenticated,
            branches,
            Self::progress_frames(&metadata),
            Self::streams(&metadata),
            Box::pin(frames),
        )
        .await?;
        Ok(Response::new(stream))
    }

    async fn attach(
        &self,
        request: Request<Streaming<AttachClientFrame>>,
    ) -> Result<Response<Self::AttachStream>, Status> {
        let (metadata, _extensions, frames) = request.into_parts();
        let authenticated = self.authentication.authenticate(&metadata)?;
        if let Err(rejection) = self.sdk(&metadata) {
            return Ok(Response::new(refused_call(rejection).await));
        }
        let branches = Self::branch_frames(&metadata);
        let stream = attach::serve(
            self,
            authenticated,
            branches,
            Self::progress_frames(&metadata),
            Box::pin(frames),
        )
        .await?;
        Ok(Response::new(stream))
    }

    /// Requests that the call stop, and answers where it stands afterwards. A party the cancel rule refuses
    /// and a call that does not exist are answered alike.
    async fn cancel(
        &self,
        request: Request<CancelRequest>,
    ) -> Result<Response<CancelResponse>, Status> {
        let (metadata, _extensions, request) = request.into_parts();
        let authenticated = self.authentication.authenticate(&metadata)?;
        self.sdk(&metadata)
            .map_err(|rejection| rejection_status(&rejection))?;
        let party = self.party(&authenticated, &request.on_behalf_of).await?;
        let status = match &request.selector {
            Some(cancel_request::Selector::CallId(call_id)) => {
                let call_id = parse_call_id(call_id).map_err(|not_a_call| not_a_call.status())?;
                let reason = parse_cancel_reason(&request.reason)
                    .map_err(|not_a_reason| not_a_reason.status())?;
                self.cancel_call(party, call_id, reason).await?
            }
            Some(cancel_request::Selector::Key(key)) => {
                let lists = Self::lists(&metadata, cancel_by_key::CAPABILITY);
                cancel_by_key::serve(self, party, key, &request.reason, lists).await?
            }
            None => return Err(ProtocolViolation::NoSelector.status()),
        };
        Ok(Response::new(CancelResponse {
            status: Some(status),
        }))
    }

    /// Where the call a party asked about stands, with the result a finished one kept if the request asks
    /// for it.
    async fn get_call(
        &self,
        request: Request<GetCallRequest>,
    ) -> Result<Response<CallStatus>, Status> {
        let (metadata, _extensions, request) = request.into_parts();
        let authenticated = self.authentication.authenticate(&metadata)?;
        self.sdk(&metadata)
            .map_err(|rejection| rejection_status(&rejection))?;
        let party = self.party(&authenticated, &request.on_behalf_of).await?;
        let call_id = parse_call_id(&request.call_id).map_err(|not_a_call| not_a_call.status())?;
        let lookup =
            (self.calls.look_up)(party, call_id, self.authentication.listener().clone()).await;
        let status = call_status(call_id, lookup, request.include_result)?;
        Ok(Response::new(fit_call_status(
            status,
            self.largest_message(),
        )))
    }

    /// Serves one responder instance's Session: the registrations it holds, the invocations its credits
    /// claim, and the results it reports.
    async fn session(
        &self,
        request: Request<Streaming<SessionClientFrame>>,
    ) -> Result<Response<Self::SessionStream>, Status> {
        let (metadata, _extensions, frames) = request.into_parts();
        let authenticated = self.authentication.authenticate_session(&metadata)?;
        let sdk = self.metadata_sdk(&metadata)?;
        let stream = session::serve(self, authenticated, sdk, Box::pin(frames)).await?;
        Ok(Response::new(stream))
    }
}

/// The call stream of an RPC refused before its first client frame: one `Final` frame, and the RPC then
/// completes `OK` as every call that carries an outcome does.
async fn refused_call(rejection: Rejection) -> FrameStream<InvokeServerFrame> {
    single_frame(final_outcome(
        AdmissionError::Rejected(rejection).outcome(),
        &[],
    ))
    .await
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;

#[cfg(test)]
#[path = "unary_refusal_test.rs"]
mod unary_refusal_test;
