//! The Session as a responder opens it: the `Hello` it is opened with, and the Session the node then serves.

pub mod asked;
pub mod conversation;
pub mod flight;
pub mod frames;
pub mod hello;
pub mod invocations;
pub mod seating;
pub mod use_cases;

use std::sync::Arc;

use ostrel_core::open_count::Open;
use ostrel_core::responders::{RegisterRefused, Registered, SessionRegistrations};
use ostrel_core::sdk_support::SdkSupport;
use ostrel_gateway_proto::identifiers::AttemptRef;
use ostrel_gateway_proto::ostrel::gateway::v1 as wire;
use tonic::Status;

use self::frames::DRAIN_ACK;
use self::hello::{MetadataSdk, agreed_sdk, first_hello, resumed, served_protocol, streams_of};
use self::use_cases::Session;
use crate::gateway::GatewayService;
use crate::gateway::authentication::AuthenticatedCaller;
use crate::gateway::frame_stream::{ClientFrames, FrameStream, frame_channel, next_frame};
use crate::gateway::status::{INTERNAL_DETAIL, ProtocolViolation, rejection_status};

/// A Session the node opened, with everything its `Welcome` and the answers that follow it carry.
pub(crate) struct Opened {
    session: Session,
    sdk: SdkSupport,
    /// The answer to every registration a resume named, each with the reference that named it.
    registrations: Vec<(String, Result<Registered, RegisterRefused>)>,
    /// The attempts a resume named that have already ended.
    gone: Vec<AttemptRef>,
    /// Whether the `Hello` lists `drain_ack`, which is what makes the node answer a `Drain`.
    drain_ack: bool,
    /// Counts the Session in the node's gauge of open Sessions until the Session is dropped, however it ends.
    open: Open,
}

/// Serves one `Session` of a responder the node authenticated: it reads the `Hello`, opens the Session,
/// re-binds what a resume named, and then exchanges the frames of the Session.
///
/// Only the responder's own mistake refuses the RPC, before a frame of the Session is written: a first frame
/// that is not a `Hello`, a frame it sent before its `Welcome`, a `Hello` that disagrees with its metadata
/// about the SDK it comes from, a `Hello` of another protocol than the one the node serves, and instance labels
/// the caps refuse.
pub async fn serve(
    service: &GatewayService,
    authenticated: AuthenticatedCaller,
    sdk: MetadataSdk,
    mut frames: ClientFrames<wire::SessionClientFrame>,
) -> Result<FrameStream<wire::SessionServerFrame>, Status> {
    let hello = first_hello(&mut frames).await?;
    served_protocol(&hello).map_err(|unserved| unserved.status())?;
    agreed_sdk(&hello, &sdk).map_err(|disagreement| disagreement.status())?;
    let opened = open(service, &authenticated, hello, sdk).await?;
    // The `Welcome` is the first frame the node writes, so a frame already waiting here is one the responder
    // sent before it had one.
    match pending_frame(&mut frames).await {
        None => {}
        Some(Err(status)) => return Err(status),
        Some(Ok(_early)) => return Err(ProtocolViolation::FrameBeforeWelcome.status()),
    }
    let (sink, stream) = frame_channel();
    let service = service.clone();
    tokio::spawn(async move { conversation::converse(&service, opened, frames, &sink).await });
    Ok(stream)
}

/// The Session the `Hello` opens: the access token it is authenticated by, the responder instance it names,
/// and the registrations and attempts a resume re-binds.
async fn open(
    service: &GatewayService,
    authenticated: &AuthenticatedCaller,
    hello: wire::Hello,
    declared: MetadataSdk,
) -> Result<Opened, Status> {
    let sdk = declared.support;
    let token = (service.responders.authenticate)(authenticated.client_token().map(str::to_owned))
        .await
        .map_err(|rejection| rejection_status(&rejection))?;
    let instance = (service.responders.instance)(token)
        .declaring(declared.named.map(|named| named.to_string()));
    let session = Session::new(
        instance,
        SessionRegistrations::listing(streams_of(&hello)),
        Arc::clone(&service.seats),
    );
    let drain_ack = hello.capabilities.iter().any(|listed| listed == DRAIN_ACK);
    match hello.resume {
        None => Ok(Opened {
            session,
            sdk,
            registrations: Vec::new(),
            gone: Vec::new(),
            drain_ack,
            open: service.responders.sessions.enter(),
        }),
        Some(resume) => resume_session(service, session, sdk, drain_ack, resume).await,
    }
}

/// Re-binds what a reconnecting responder still holds, before the `Welcome` that reports the attempts of it
/// that have ended.
async fn resume_session(
    service: &GatewayService,
    session: Session,
    sdk: SdkSupport,
    drain_ack: bool,
    resume: wire::Resume,
) -> Result<Opened, Status> {
    let references: Vec<String> = resume
        .registrations
        .iter()
        .map(|register| register.reg_ref.clone())
        .collect();
    let request = resumed(resume).map_err(|violation| violation.status())?;
    let (session, rebound) = (service.responders.resume)(session, request).await;
    let rebound = match rebound {
        Ok(rebound) => rebound,
        // Every registration of a resume is answered on its own, so a refusal of the whole of it is a
        // write the node could not make.
        Err(error) => {
            tracing::warn!(reason = %error, "a session's resume could not be written");
            return Err(Status::internal(INTERNAL_DETAIL));
        }
    };
    Ok(Opened {
        session,
        sdk,
        registrations: references.into_iter().zip(rebound.registrations).collect(),
        gone: gone(&rebound.attempts),
        drain_ack,
        open: service.responders.sessions.enter(),
    })
}

/// The attempts a resume named that the Backend no longer holds, which a responder stops sending results for.
fn gone(attempts: &[(AttemptRef, ostrel_core::responders::AttemptState)]) -> Vec<AttemptRef> {
    attempts
        .iter()
        .filter(|(_attempt, state)| matches!(state, ostrel_core::responders::AttemptState::Gone))
        .map(|(attempt, _gone)| attempt.clone())
        .collect()
}

/// The client frame already waiting to be read, if any.
async fn pending_frame(
    frames: &mut ClientFrames<wire::SessionClientFrame>,
) -> Option<Result<wire::SessionClientFrame, Status>> {
    tokio::select! {
        biased;
        frame = next_frame(frames) => frame,
        () = std::future::ready(()) => None,
    }
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
