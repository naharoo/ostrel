//! The runtime a Rust caller reaches Ostrel through, and the library the generated clients of
//! `protoc-gen-ostrel` are written against.
//!
//! A [`Client`] holds one connection to a gRPC Listener and the access token every rpc of it carries. It
//! submits a [`Call`] and answers either a [`CallHandle`] on the call Ostrel accepted or how the call ended;
//! waiting on the handle re-attaches through a stream that breaks, transparently, for as long as the call's
//! deadline leaves room.
//!
//! ```no_run
//! use ostrel_sdk::{Attachment, Call, Client, Completion};
//! use ostrel_gateway_proto::identifiers::OpId;
//!
//! # async fn create(request: Vec<u8>) -> Result<(), Box<dyn std::error::Error>> {
//! let ostrel = Client::from_env().await?;
//! let op: OpId = "acme.orders.v1.Orders/Create".parse()?;
//!
//! match ostrel.call(Call::of(op, request)).await {
//!     Completion::Response(response) => { /* decode the op's response */ }
//!     Completion::Declared(error) => { /* decode the op's own error */ }
//!     Completion::Failed(failure) => { /* failure.code(), failure.executed() */ }
//! }
//! # let _ = Attachment::Ended(Completion::Response(Vec::new()));
//! # Ok(())
//! # }
//! ```
//!
//! A call whose stream breaks **before** Ostrel accepted it is submitted again only if the contract marks it
//! as one the node can recognise by its key (the generated client marks the calls of an `AT_LEAST_ONCE` op that
//! has a key source), at most four submissions in all. Any other call is never submitted again: the node may
//! have admitted it, so the failure reports `UNAVAILABLE` with an execution of `UNKNOWN` and the caller decides.
//! The one exception is a request the sdk proved never written (the connection could not be made, or the node
//! reset its stream `REFUSED_STREAM`): no node could have read it, so it is sent once more on a connection of
//! its own, whatever the call is, and that sending counts toward no submission of the four.
//!
//! A call runs under an `ostrel.call` span and a handler under an `ostrel.handle` span of the application's
//! OpenTelemetry tracer provider, which this crate never sets. A handler's future is built and polled inside its
//! span's context; **work it spawns on another task does not inherit that context**, so such a task carries it
//! itself (`FutureExt::with_current_context`).

mod assertion;
pub mod backoff;
pub mod bounds;
pub mod call;
mod channel;
pub mod client;
mod codes;
pub mod config;
mod conversation;
mod gateway;
pub mod handle;
pub mod outcome;
mod propagation;
pub mod responder;
mod resubmission;
mod rpc_code;
mod runtime_range;
pub mod snapshot;
mod stream_credit;
mod streaming;
#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub mod test_hooks;
pub mod time;
pub mod token;
mod transport;

pub use crate::call::{
    Call, CallTimeout, CallTimeoutError, CancelReason, CancelReasonError, ClientRequestId,
    MetadataName, MetadataNameError, UserToken, UserTokenError,
};
pub use crate::client::{
    Attachment, BroadcastAttachment, CAPABILITIES, Client, ClientError, RESPONDER_CAPABILITIES,
    SDK_NAME, SDK_VERSION, StatusRead,
};
pub use crate::config::{
    AuthMethod, ClientId, ClientIdError, ClientSecret, ClientSecretError, Config, ConfigError,
    Credentials, Endpoint, EndpointError, PrivateKey, PrivateKeyError, Settings, UnknownAuthMethod,
};
pub use crate::conversation::{AcceptedCall, ProgressReport};
pub use crate::gateway::RpcFailed;
pub use crate::handle::{
    BranchResult, BranchStream, BroadcastHandle, CallHandle, CancelError, Collected,
    ProgressObserver,
};
pub use crate::outcome::{
    CallError, Completion, Declared, DeclaredError, Executed, Failure, Interruption, OutcomeCode,
    ProtocolViolation, RejectReason, ServerFrameKind, StreamBroken,
};
pub use crate::responder::attributes::{AttributeValue, Attributes};
pub use crate::responder::ctx::{Cancelled, Ctx, ForwardedToken, Identity};
pub use crate::responder::frames::SessionViolation;
pub use crate::responder::handler_error::HandlerError;
pub use crate::responder::handlers::{
    DeclaredReply, Handled, Handler, HandlerFuture, Handlers, HandlersError, IntoHandlers,
};
pub use crate::responder::labels::{InstanceLabels, InstanceLabelsError};
pub use crate::responder::registration::RegistrationError;
pub use crate::responder::serve::{Ready, Serve, ServeError};
pub use crate::responder::stream::{
    Incoming, IncomingError, RawIncoming, RawSender, Sender, StreamKind,
};
pub use crate::rpc_code::RpcCode;
pub use crate::runtime_range::require_runtime;
pub use crate::snapshot::{CallSnapshot, CallState};
pub use crate::streaming::{ItemSender, ItemStream, ResponseWait, SendError, StreamEnded};
pub use crate::time::{Moment, Sleep, Time, TimeSource, Wait};
pub use crate::token::TokenError;
pub use crate::transport::ConnectError;
pub use futures_core::Stream;

/// The content hash of a contract's descriptor set, which a call names the revision it was compiled from by.
pub use ostrel_gateway_proto::canonical_descriptor_set::ContentHash;
/// The identifiers a caller or a responder names, and the errors of building them.
pub mod identifiers {
    pub use ostrel_gateway_proto::identifiers::{
        AttemptNumber, AttemptNumberError, AttemptRef, Branch, CallId, ContractPackage,
        ContractPackageError, GroupName, GroupNameError, IdError, OpId, OpIdError, RegId,
    };
}
/// The checked literals a generated stub builds its op ids with.
pub use ostrel_gateway_proto::{content_hash, op_id};

#[cfg(test)]
mod manual_time;
#[cfg(test)]
mod test_support;
