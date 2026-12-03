use bytes::Bytes;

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
