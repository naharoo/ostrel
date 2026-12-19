//! The scripted node: an HTTP/2 server that speaks the gateway protocol and the token endpoint, and does what a
//! scenario says instead of what a node would. It decides nothing: every frame it writes is one a scenario
//! wrote, and every frame a client wrote is kept, in order, until a scenario reads it.

use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;

use bytes::Bytes;

use crate::rpc::Rpc;
use crate::scenario::ConnectionMode;

/// What a scenario asked of the node that it cannot do.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NodeError {
    #[error("the node has seen no connection {0}")]
    UnknownConnection(u64),
    #[error("the exchange is over: {0}")]
    Over(String),
}

/// What a client sent on an exchange, in the order it sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incoming {
    Message(Bytes),
    HalfClose,
    Reset(Option<h2::Reason>),
    Violation(String),
}

/// A gRPC status the node ends an exchange with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrpcStatus {
    code: u32,
    message: String,
}

impl GrpcStatus {
    pub fn new(code: u32, message: &str) -> Self {
        Self {
            code,
            message: message.to_owned(),
        }
    }
}

/// How the node closes a connection with a `GOAWAY`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoAway {
    Graceful,
    Abrupt(h2::Reason),
}

/// What the node counts, which a scenario waits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counters {
    pub connections: u64,
    pub refused: u64,
    pub live: u64,
    pub exchanges: u64,
}

/// One rpc a client opened.
pub struct Exchange {
    rpc: Rpc,
    connection: u64,
    headers: BTreeMap<String, String>,
}

impl Exchange {
    pub fn rpc(&self) -> Rpc {
        self.rpc
    }

    pub fn connection(&self) -> u64 {
        self.connection
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }

    pub async fn next(&self) -> Incoming {
        Incoming::Violation(String::new())
    }

    pub fn unread(&self) -> Vec<Incoming> {
        Vec::new()
    }

    pub async fn until_unread(&self, count: usize) {
        let _ = count;
    }

    pub async fn send(&self, message: &[u8]) -> Result<(), NodeError> {
        let _ = message;
        Err(NodeError::Over(String::new()))
    }

    pub async fn finish(&self, status: &GrpcStatus) -> Result<(), NodeError> {
        let _ = status;
        Err(NodeError::Over(String::new()))
    }

    pub fn reset(&self, reason: h2::Reason) {
        let _ = reason;
    }

    pub async fn reply_http(&self, status: u16, body: &str) -> Result<(), NodeError> {
        let _ = (status, body);
        Err(NodeError::Over(String::new()))
    }
}

/// The scripted node.
pub struct Node;

impl Node {
    pub async fn start() -> io::Result<Self> {
        Err(io::Error::other("not implemented"))
    }

    pub fn grpc_address(&self) -> String {
        String::new()
    }

    pub fn token_address(&self) -> String {
        String::new()
    }

    pub async fn accept(&self, rpc: Rpc) -> Arc<Exchange> {
        let _ = rpc;
        std::future::pending().await
    }

    pub fn connections(&self, mode: ConnectionMode) {
        let _ = mode;
    }

    pub fn counters(&self) -> Counters {
        Counters {
            connections: 0,
            refused: 0,
            live: 0,
            exchanges: 0,
        }
    }

    pub async fn until(&self, condition: impl Fn(&Counters) -> bool) {
        let _ = condition;
        std::future::pending::<()>().await;
    }

    pub fn go_away(&self, connection: u64, how: GoAway) -> Result<(), NodeError> {
        let _ = (connection, how);
        Err(NodeError::Over(String::new()))
    }

    pub fn hang_up(&self, connection: u64) -> Result<(), NodeError> {
        let _ = connection;
        Err(NodeError::Over(String::new()))
    }

    pub fn unclaimed(&self) -> Vec<Arc<Exchange>> {
        Vec::new()
    }
}

#[cfg(test)]
#[path = "node_test.rs"]
mod node_test;
