//! The `Hello` that opens a Session: the SDK it must agree with its own metadata about, the registrations
//! and attempts a resume re-binds, and the `Register` the core takes.

use ostrel_core::responders::{RegistrationRequest, ResumeRequest};
use ostrel_core::sdk_support::{Sdk, SdkSupport};
use ostrel_proto::ostrel::gateway::v1 as wire;
use ostrel_proto::ostrel::gateway::v1::session_client_frame::Frame;
use tonic::Status;

use crate::gateway::frame_stream::{ClientFrames, next_frame};
use crate::gateway::session::asked::attempt_ref;
use crate::gateway::status::ProtocolViolation;

/// The SDK a Session's RPC named in its metadata, with how this release treats it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetadataSdk {
    pub support: SdkSupport,
    /// `None` where the metadata named no SDK this node can read.
    pub named: Option<Sdk>,
}

/// The `Hello` that opens the Session, read before anything else of it. Every other first frame, and a
/// stream that ends before one arrives, is the responder's own mistake.
pub async fn first_hello(
    frames: &mut ClientFrames<wire::SessionClientFrame>,
) -> Result<wire::Hello, Status> {
    match next_frame(frames).await {
        None => Err(ProtocolViolation::NoHello.status()),
        Some(Err(status)) => Err(status),
        Some(Ok(frame)) => match frame.frame {
            Some(Frame::Hello(hello)) => Ok(hello),
            Some(
                Frame::Register(_)
                | Frame::Deregister(_)
                | Frame::Grant(_)
                | Frame::Heartbeat(_)
                | Frame::Result(_)
                | Frame::Item(_)
                | Frame::StreamCredits(_)
                | Frame::HalfClose(_)
                | Frame::Reauth(_)
                | Frame::Drain(_),
            )
            | None => Err(ProtocolViolation::FirstFrameNotHello.status()),
        },
    }
}

/// Whether the `Hello` names the SDK its RPC's metadata named.
///
/// A responder that names none leaves the metadata to speak for it. One that names another SDK than the
/// support window read would show the operator an identity the window was never applied to, so the two must
/// agree or the Session is refused.
pub fn agreed_sdk(hello: &wire::Hello, metadata: &MetadataSdk) -> Result<(), ProtocolViolation> {
    if hello.sdk.is_empty() && hello.sdk_version.is_empty() {
        return Ok(());
    }
    let named = format!("{}/{}", hello.sdk, hello.sdk_version);
    let hello = named
        .parse::<Sdk>()
        .map_err(ProtocolViolation::HelloNamesNoSdk)?;
    match &metadata.named {
        None => Err(ProtocolViolation::MetadataNamesNoSdk {
            hello: hello.to_string(),
        }),
        Some(read) if *read == hello => Ok(()),
        Some(read) => Err(ProtocolViolation::SdkDisagrees {
            hello: hello.to_string(),
            metadata: read.to_string(),
        }),
    }
}

/// What a resume re-binds: the registrations the responder keeps and the attempts it is still running.
pub fn resumed(resume: wire::Resume) -> Result<ResumeRequest, ProtocolViolation> {
    Ok(ResumeRequest {
        registrations: resume.registrations.into_iter().map(registration).collect(),
        in_flight: resume
            .in_flight
            .iter()
            .map(attempt_ref)
            .collect::<Result<_, _>>()?,
    })
}

/// A `Register` frame as the core takes it. Every value travels as the responder wrote it: the core parses
/// each one and names the one it refuses.
pub fn registration(register: wire::Register) -> RegistrationRequest {
    RegistrationRequest {
        reg_id: Some(register.reg_id).filter(|named| !named.is_empty()),
        group: register.group,
        ops: register.ops,
        capacity: register.capacity,
        descriptor_set: register.descriptor_set,
        descriptor_hash: register.descriptor_hash,
        labels: Some(register.labels.into_iter().collect()),
    }
}

/// A registration of a Session whose `Hello` does not list `registration_labels`: the labels its frame carries
/// are not read, and the registration keeps the `Hello`'s.
pub fn without_labels(request: RegistrationRequest) -> RegistrationRequest {
    RegistrationRequest {
        labels: None,
        ..request
    }
}

#[cfg(test)]
#[path = "hello_test.rs"]
mod hello_test;
