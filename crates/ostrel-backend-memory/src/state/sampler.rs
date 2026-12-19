use ostrel_backend::types::SamplerLease;
use ostrel_gateway_proto::identifiers::{NodeId, Ts};

/// The one sampler lease of the Backend: who holds it and until when.
#[derive(Debug, Default)]
pub(crate) struct SamplerState {
    holder: Option<Holder>,
}

#[derive(Debug, Clone, Copy)]
struct Holder {
    node: NodeId,
    expires_at: Ts,
}

impl SamplerState {
    /// Grants the lease to `node` until `expires_at` when it is free, its end has come or `node` holds it;
    /// otherwise names the holder and changes nothing.
    pub(crate) fn acquire(&mut self, node: NodeId, now: Ts, expires_at: Ts) -> SamplerLease {
        match self.holder {
            Some(holder) if holder.expires_at > now && holder.node != node => {
                SamplerLease::HeldBy(holder.node)
            }
            _ => {
                self.holder = Some(Holder { node, expires_at });
                SamplerLease::Held
            }
        }
    }

    /// Frees the lease if `node` holds it.
    pub(crate) fn release(&mut self, node: &NodeId) {
        if self.holder.is_some_and(|holder| holder.node == *node) {
            self.holder = None;
        }
    }
}

#[cfg(test)]
#[path = "sampler_test.rs"]
mod sampler_test;
