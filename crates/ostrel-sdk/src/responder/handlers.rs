//! The handlers a responder serves: one function per op of one contract, and the contract they belong to.
//!
//! A generated stub builds [`Handlers`] from the handler trait a service's author implemented; nothing in
//! here is meant to be written by hand.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use ostrel_gateway_proto::canonical_descriptor_set::{ContentHash, ContentHashError};
use ostrel_gateway_proto::identifiers::{OpId, OpIdError};

use crate::responder::ctx::Ctx;
use crate::responder::stream::{RawIncoming, RawSender, StreamKind};

/// What a handler is running: its answer, once it has one.
pub type HandlerFuture = Pin<Box<dyn Future<Output = Handled> + Send>>;

type Run = Arc<dyn Fn(Ctx, Vec<u8>) -> HandlerFuture + Send + Sync>;
type StreamRun = Arc<dyn Fn(Ctx, Vec<u8>, RawIncoming, RawSender) -> HandlerFuture + Send + Sync>;

/// How a handler is run: with the request of a unary op, or with the ends of a stream.
#[derive(Clone)]
enum Serving {
    Unary(Run),
    Stream(StreamKind, StreamRun),
}

/// What an attempt hands the handler it starts.
pub(crate) enum Start {
    Unary(Vec<u8>),
    Stream {
        request: Vec<u8>,
        incoming: RawIncoming,
        sender: RawSender,
    },
}

/// How a handler ended, in the terms the wire speaks: bytes, since the runtime holds no codec.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Handled {
    /// The encoded response of the op.
    Response(Vec<u8>),
    /// An error the op declares.
    Declared(DeclaredReply),
    /// An error the op does not declare, such as a request that does not decode. `description` is for the
    /// responder's own log: the node is told only that the handler failed with an error the op does not
    /// declare.
    Undeclared { description: String },
    /// The handler stopped because its call was cancelled, which the node is told as it is.
    Cancelled,
}

/// An error an op declares, as a handler reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredReply {
    type_name: String,
    payload: Vec<u8>,
    retryable: bool,
    message: String,
}

impl DeclaredReply {
    /// The error of the protobuf type `type_name`, encoded as `payload`.
    pub fn new(type_name: &str, payload: Vec<u8>) -> Self {
        Self {
            type_name: type_name.to_owned(),
            payload,
            retryable: false,
            message: String::new(),
        }
    }

    /// Vouches that the handler committed nothing, so the attempt may be tried again.
    #[must_use]
    pub fn retryable(mut self) -> Self {
        self.retryable = true;
        self
    }

    /// A human-readable message, which the node sanitizes before a caller sees it.
    #[must_use]
    pub fn with_message(mut self, message: String) -> Self {
        self.message = message;
        self
    }

    pub fn type_name(&self) -> &str {
        &self.type_name
    }

    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    pub fn is_retryable(&self) -> bool {
        self.retryable
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

/// The function that serves one op.
#[derive(Clone)]
pub struct Handler {
    op: OpId,
    serving: Serving,
}

impl std::fmt::Debug for Handler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Handler")
            .field("op", &self.op)
            .finish_non_exhaustive()
    }
}

/// What a responder is made of: the handlers of a contract, or the reason they could not be made, which the
/// responder answers when it runs.
pub trait IntoHandlers {
    fn into_handlers(self) -> Result<Handlers, HandlersError>;
}

impl IntoHandlers for Handlers {
    fn into_handlers(self) -> Result<Handlers, HandlersError> {
        Ok(self)
    }
}

impl IntoHandlers for Result<Handlers, HandlersError> {
    fn into_handlers(self) -> Result<Handlers, HandlersError> {
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum HandlersError {
    #[error("`{op}` is no op id: {source}")]
    OpUnreadable { op: String, source: OpIdError },
    #[error("the content hash of the contract is unreadable: {source}")]
    ContentHashUnreadable { source: ContentHashError },
    #[error("no handler is given to serve")]
    NoHandlers,
    #[error("the op `{op}` has two handlers")]
    OpHandledTwice { op: OpId },
    #[error("the handlers belong to two contracts, `{ours}` and `{theirs}`")]
    DifferentContracts {
        ours: ContentHash,
        theirs: ContentHash,
    },
}

impl Handler {
    /// The handler of the op named `op`, which `run` answers each invocation of.
    pub fn of<Run>(op: &str, run: Run) -> Result<Self, HandlersError>
    where
        Run: Fn(Ctx, Vec<u8>) -> HandlerFuture + Send + Sync + 'static,
    {
        let op = op
            .parse::<OpId>()
            .map_err(|source| HandlersError::OpUnreadable {
                op: op.to_owned(),
                source,
            })?;
        Ok(Self::for_op(op, run))
    }

    /// The handler of `op`, which `run` answers each invocation of. Generated code names its ops with
    /// `op_id!`, which a build refuses when the text is no op id, so nothing here can fail.
    pub fn for_op<Run>(op: OpId, run: Run) -> Self
    where
        Run: Fn(Ctx, Vec<u8>) -> HandlerFuture + Send + Sync + 'static,
    {
        Self {
            op,
            serving: Serving::Unary(Arc::new(run)),
        }
    }

    /// The handler of a request-stream op: it is given the request and the sender of its items.
    pub fn for_request_stream<Run>(op: OpId, run: Run) -> Self
    where
        Run: Fn(Ctx, Vec<u8>, RawSender) -> HandlerFuture + Send + Sync + 'static,
    {
        Self::streaming(
            op,
            StreamKind::RequestStream,
            move |ctx, request, _incoming, sender| run(ctx, request, sender),
        )
    }

    /// The handler of a stream-request op: it is given its caller's items.
    pub fn for_stream_request<Run>(op: OpId, run: Run) -> Self
    where
        Run: Fn(Ctx, RawIncoming) -> HandlerFuture + Send + Sync + 'static,
    {
        Self::streaming(
            op,
            StreamKind::StreamRequest,
            move |ctx, _request, incoming, _sender| run(ctx, incoming),
        )
    }

    /// The handler of a channel op: it is given its caller's items and the sender of its own.
    pub fn for_channel<Run>(op: OpId, run: Run) -> Self
    where
        Run: Fn(Ctx, RawIncoming, RawSender) -> HandlerFuture + Send + Sync + 'static,
    {
        Self::streaming(
            op,
            StreamKind::Channel,
            move |ctx, _request, incoming, sender| run(ctx, incoming, sender),
        )
    }

    fn streaming<Run>(op: OpId, kind: StreamKind, run: Run) -> Self
    where
        Run: Fn(Ctx, Vec<u8>, RawIncoming, RawSender) -> HandlerFuture + Send + Sync + 'static,
    {
        Self {
            op,
            serving: Serving::Stream(kind, Arc::new(run)),
        }
    }

    pub fn op(&self) -> &OpId {
        &self.op
    }

    /// The exchange pattern this handler serves when its op is a stream, and none for a unary op.
    pub fn stream_kind(&self) -> Option<StreamKind> {
        match &self.serving {
            Serving::Unary(_run) => None,
            Serving::Stream(kind, _run) => Some(*kind),
        }
    }

    /// Runs the handler. `start` must be the kind this handler serves.
    pub(crate) fn call(self, ctx: Ctx, start: Start) -> HandlerFuture {
        match (self.serving, start) {
            (Serving::Unary(run), Start::Unary(payload)) => run(ctx, payload),
            (
                Serving::Stream(_kind, run),
                Start::Stream {
                    request,
                    incoming,
                    sender,
                },
            ) => run(ctx, request, incoming, sender),
            (Serving::Unary(_), Start::Stream { .. }) | (Serving::Stream(..), Start::Unary(_)) => {
                Box::pin(async {
                    Handled::Undeclared {
                        description: "a handler was started as another kind of op".to_owned(),
                    }
                })
            }
        }
    }
}

/// The handlers of the ops of one contract, with the contract they were generated from, which a registration
/// names the ops of.
#[derive(Debug, Clone)]
pub struct Handlers {
    descriptor_set: &'static [u8],
    content_hash: ContentHash,
    by_op: BTreeMap<OpId, Handler>,
}

impl Handlers {
    /// The handlers of the contract whose canonical descriptor set is `descriptor_set` and whose content
    /// hash is `content_hash`.
    pub fn new(
        descriptor_set: &'static [u8],
        content_hash: &str,
        handlers: Vec<Handler>,
    ) -> Result<Self, HandlersError> {
        let content_hash = content_hash
            .parse::<ContentHash>()
            .map_err(|source| HandlersError::ContentHashUnreadable { source })?;
        Self::for_contract(descriptor_set, content_hash, handlers)
    }

    /// The handlers of the contract whose canonical descriptor set is `descriptor_set` and whose content
    /// hash is `content_hash`, which generated code builds with `content_hash!`.
    pub fn for_contract(
        descriptor_set: &'static [u8],
        content_hash: ContentHash,
        handlers: Vec<Handler>,
    ) -> Result<Self, HandlersError> {
        if handlers.is_empty() {
            return Err(HandlersError::NoHandlers);
        }
        let mut served = Self {
            descriptor_set,
            content_hash,
            by_op: BTreeMap::new(),
        };
        for handler in handlers {
            served.add(handler)?;
        }
        Ok(served)
    }

    /// The handlers of two services of one contract, served together.
    pub fn and(mut self, other: Self) -> Result<Self, HandlersError> {
        if self.content_hash != other.content_hash {
            return Err(HandlersError::DifferentContracts {
                ours: self.content_hash,
                theirs: other.content_hash,
            });
        }
        for handler in other.by_op.into_values() {
            self.add(handler)?;
        }
        Ok(self)
    }

    fn add(&mut self, handler: Handler) -> Result<(), HandlersError> {
        if self.by_op.contains_key(handler.op()) {
            return Err(HandlersError::OpHandledTwice {
                op: handler.op().clone(),
            });
        }
        self.by_op.insert(handler.op().clone(), handler);
        Ok(())
    }

    /// The ops that have a handler, in op id order.
    pub fn ops(&self) -> impl Iterator<Item = &OpId> {
        self.by_op.keys()
    }

    pub(crate) fn handler(&self, op: &OpId) -> Option<&Handler> {
        self.by_op.get(op)
    }

    /// The canonical descriptor set of the contract the handlers serve.
    pub fn descriptor_set(&self) -> &'static [u8] {
        self.descriptor_set
    }

    pub fn content_hash(&self) -> &ContentHash {
        &self.content_hash
    }
}

#[cfg(test)]
#[path = "handlers_test.rs"]
mod handlers_test;
