//! The nodes as they are now: what the remote rig finds, checks and connects to after the reset of each benchmark.
//! Everything it asks of a node goes through [`Access`], so that what is asked again after a reset is tested with a
//! double that moves the nodes, and not only with a counter that builds another rig.

use std::io::Write as _;

use ostrel_bench::remote::NodeUrls;
use ostrel_bench::reset::Attempt;
use ostrel_bench::support_window::{self, Status};

/// Everything the establishing asks of the world outside the rig.
pub(crate) trait Access {
    type Caller;

    /// The nodes the input names, found now.
    fn resolve(&self) -> impl Future<Output = Result<Vec<NodeUrls>, String>>;
    /// Whether the node at `ops` answers ready.
    fn ready(&self, ops: &str) -> impl Future<Output = bool>;
    /// What `/metrics` of the node at `ops` says.
    fn metrics(&self, ops: &str) -> impl Future<Output = Result<String, String>>;
    /// The token the control API is asked with, taken from the node at `data` when the input holds credentials.
    fn control_token(&self, data: &str) -> impl Future<Output = Result<String, String>>;
    /// A caller connected to the node at `data`.
    fn caller(&self, data: &str) -> impl Future<Output = Result<Self::Caller, String>>;
}

/// What an establishing came to, before the rig is built from it.
pub(crate) struct Connected<C> {
    pub(crate) nodes: Vec<NodeUrls>,
    pub(crate) control_token: String,
    pub(crate) callers: Vec<C>,
}

pub(crate) struct Cloud<A> {
    pub(crate) access: A,
    pub(crate) expected: usize,
}

impl<A: Access> Cloud<A> {
    /// One try: resolve, count, ask every node ready, read every node's version and check the window, take the
    /// token, connect a caller to each node. Nothing of an earlier try is kept.
    pub(crate) async fn try_connect(&self) -> Attempt<Connected<A::Caller>> {
        let nodes = match self.access.resolve().await {
            Ok(nodes) => nodes,
            Err(why) => return Attempt::NotYet(why),
        };
        if nodes.len() != self.expected {
            return Attempt::NotYet(format!(
                "{} nodes resolved, {} expected",
                nodes.len(),
                self.expected
            ));
        }
        for node in &nodes {
            if !self.access.ready(&node.ops).await {
                return Attempt::NotYet(format!("node {} is not ready", node.ops));
            }
        }
        let mut announced = Vec::with_capacity(nodes.len());
        for node in &nodes {
            match self.access.metrics(&node.ops).await {
                Ok(text) => announced.push((node.ops.clone(), text)),
                Err(why) => return Attempt::NotYet(why),
            }
        }
        let statuses = match support_window::check_nodes(&announced, env!("CARGO_PKG_VERSION")) {
            Ok(statuses) => statuses,
            Err(refusal) => return Attempt::Refused(refusal.to_string()),
        };
        if let Err(why) = tell_versions(&announced, statuses) {
            return Attempt::NotYet(why);
        }
        let Some(first) = nodes.first() else {
            return Attempt::NotYet("no node resolved".to_owned());
        };
        let control_token = match self.access.control_token(&first.data).await {
            Ok(token) => token,
            Err(why) => return Attempt::NotYet(why),
        };
        let mut callers = Vec::with_capacity(nodes.len());
        for node in &nodes {
            match self.access.caller(&node.data).await {
                Ok(caller) => callers.push(caller),
                Err(why) => return Attempt::NotYet(why),
            }
        }
        Attempt::Ready(Connected {
            nodes,
            control_token,
            callers,
        })
    }
}

fn tell_versions(
    announced: &[(String, String)],
    statuses: Vec<(String, Status)>,
) -> Result<(), String> {
    for ((node, text), (_node, status)) in announced.iter().zip(statuses) {
        let version =
            support_window::announced_version(node, text).map_err(|error| error.to_string())?;
        let status = match status {
            Status::Supported => "supported",
            Status::Deprecated => "deprecated",
        };
        writeln!(
            std::io::stdout(),
            "node {node} announces version {version}: {status}"
        )
        .map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "cloud_test.rs"]
mod cloud_test;
