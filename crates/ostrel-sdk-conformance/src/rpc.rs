//! The rpcs a scripted node serves: the five of the Gateway service, and the request for a token that is not
//! gRPC at all.

use std::fmt;

use serde::Deserialize;

/// What a client can open on the scripted node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
pub enum Rpc {
    Invoke,
    Attach,
    Cancel,
    GetCall,
    Session,
    Token,
}

impl Rpc {
    /// Every rpc, in the order a node lists them.
    pub const ALL: [Self; 6] = [
        Self::Invoke,
        Self::Attach,
        Self::Cancel,
        Self::GetCall,
        Self::Session,
        Self::Token,
    ];

    /// The rpc a request path names, if it is one of the Gateway's.
    pub fn from_path(path: &str) -> Option<Self> {
        let _ = path;
        None
    }

    /// Whether the client may send many messages and the node many back.
    pub fn is_streaming(self) -> bool {
        false
    }

    /// The protobuf type of each message the client sends, which the token request has none of.
    pub fn client_type(self) -> Option<&'static str> {
        None
    }

    /// The protobuf type of each message the node answers with.
    pub fn server_type(self) -> Option<&'static str> {
        None
    }
}

impl fmt::Display for Rpc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

#[cfg(test)]
#[path = "rpc_test.rs"]
mod rpc_test;
