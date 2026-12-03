/// What a Backend adapter supports. Capabilities degrade behaviour gracefully and never change semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the spec defines Capabilities as independent flags"
)]
pub struct Capabilities {
    /// Expired records disappear without sweeping, so sweepers may run less often.
    pub native_expiry: bool,
    /// Without notifications, nodes rely on polling alone.
    pub notifications: bool,
    /// State survives a process restart.
    pub durable: bool,
    /// Safe to share between more than one node.
    pub multi_node: bool,
    /// The largest single stored payload.
    pub max_value_bytes: u64,
}
