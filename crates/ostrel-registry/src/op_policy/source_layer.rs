use std::fmt;

/// The layer that supplied a resolved Op Policy value, shown as the effective policy's sources in the UI and
/// the Admin API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourceLayer {
    Builtin,
    /// `defaults.op_policy`, and `auth.authz` for the authorization rules.
    Cluster,
    /// `(ostrel.service_defaults)` on the op's service.
    Service,
    /// `(ostrel.op)` on the rpc.
    Op,
    /// `groups.overrides`; supplies only per-group `group_max_in_flight` limits.
    GroupOverride,
    /// A call option that tightened the value for one call.
    Caller,
}

impl SourceLayer {
    pub fn name(self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::Cluster => "cluster",
            Self::Service => "service",
            Self::Op => "op",
            Self::GroupOverride => "group_override",
            Self::Caller => "caller",
        }
    }
}

impl fmt::Display for SourceLayer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A resolved value together with the layer it came from.
#[derive(Debug, Clone, PartialEq)]
pub struct Sourced<T> {
    pub value: T,
    pub source: SourceLayer,
}

impl<T> Sourced<T> {
    pub fn new(value: T, source: SourceLayer) -> Self {
        Self { value, source }
    }
}

#[cfg(test)]
#[path = "source_layer_test.rs"]
mod source_layer_test;
