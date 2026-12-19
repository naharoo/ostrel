use std::time::Duration;

use ostrel_backend::Result;
use ostrel_backend::types::SamplerLease;
use ostrel_gateway_proto::identifiers::NodeId;
use redis::Value;

use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};
use crate::ttl::Ttl;

/// A node's request for the sampler lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Acquiring {
    node: NodeId,
    ttl: Ttl,
}

impl Acquiring {
    pub(crate) fn new(node: NodeId, ttl: Duration) -> Result<Self> {
        Ok(Self {
            node,
            ttl: crate::ttl::ttl(ttl)?,
        })
    }

    pub(crate) fn args(&self) -> ScriptArgs {
        ScriptArgs::new().text(self.node).text(self.ttl.micros())
    }

    pub(crate) fn outcome(&self, reply: Value) -> Result<SamplerLease> {
        let mut reply = Fields::new(ScriptName::AcquireSampler, reply)?;
        let tag = reply.text()?;
        match tag.as_str() {
            "held" => reply.finish().map(|()| SamplerLease::Held),
            "held_by" => {
                let holder: NodeId = reply.parse()?;
                reply.finish().map(|()| SamplerLease::HeldBy(holder))
            }
            "beyond_time_range" => Err(crate::ttl::beyond_range(self.ttl, &mut reply)),
            _ => Err(reply.unknown_tag(&tag)),
        }
    }
}

pub(crate) fn release_args(node: NodeId) -> ScriptArgs {
    ScriptArgs::new().text(node)
}

#[cfg(test)]
#[path = "sampler_test.rs"]
mod sampler_test;
