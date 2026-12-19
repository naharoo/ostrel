use ostrel_backend::types::Channel;
pub use ostrel_config::{KeyPrefix, KeyPrefixError};
use ostrel_gateway_proto::identifiers::NodeId;

/// The names the adapter gives keys and notification channels outside its scripts, each under the key
/// prefix. Scripts name their keys themselves, from the prefix they are built with.
#[derive(Debug, Clone)]
pub(crate) struct Keys {
    prefix: KeyPrefix,
}

impl Keys {
    pub(crate) fn new(prefix: KeyPrefix) -> Self {
        Self { prefix }
    }

    /// The layout version written by `migrate`.
    pub(crate) fn layout(&self) -> String {
        self.key("meta:layout")
    }

    /// The Redis pub/sub channel a notification channel is published on.
    pub(crate) fn channel(&self, channel: &Channel) -> String {
        self.key(&channel.name())
    }

    /// The set of the streaming calls with a party on `node_id`.
    pub(crate) fn node_calls(&self, node_id: &NodeId) -> String {
        self.key(&format!("calls:node:{node_id}"))
    }

    pub(crate) fn prefix(&self) -> &KeyPrefix {
        &self.prefix
    }

    fn key(&self, name: &str) -> String {
        format!("{}{name}", self.prefix)
    }
}

#[cfg(test)]
#[path = "keys_test.rs"]
mod keys_test;
