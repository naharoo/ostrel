use bytes::Bytes;
use ostrel_auth::cel::Attributes;

/// A contract check or push as the control plane receives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushRequest {
    /// The contract package, as requested; the naming step parses it.
    pub package: String,
    /// An encoded `FileDescriptorSet` with the package's files and their whole dependency closure.
    pub descriptor_set: Bytes,
    pub mode: PushMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushMode {
    Normal,
    /// `force: true`: an admin overrides breaking changes. Removing an op in use is never overridden.
    Force,
}

/// The control-plane principal asking for a check or push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlPrincipal {
    /// Recorded as the revision's `pushed_by`.
    pub subject: String,
    /// The `control` attributes `registry.ownership` rules are evaluated over.
    pub control: Attributes,
    pub role: ControlRole,
}

/// A control-plane role, resolved by the control plane from `auth.control.roles`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlRole {
    Viewer,
    Operator,
    Admin,
}
