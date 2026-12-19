//! The metadata names Ostrel keeps for itself, which no caller's custom metadata may use.

/// The names Ostrel reserves for itself and never forwards.
const RESERVED_NAMES: [&str; 4] = ["authorization", "traceparent", "tracestate", "baggage"];
/// The prefixes Ostrel and gRPC reserve for themselves.
const RESERVED_PREFIXES: [&str; 2] = ["ostrel-", "grpc-"];

/// Whether a metadata key is one Ostrel reserves for itself.
pub fn is_reserved(key: &str) -> bool {
    RESERVED_NAMES.contains(&key)
        || RESERVED_PREFIXES
            .iter()
            .any(|prefix| key.starts_with(prefix))
}

#[cfg(test)]
#[path = "reserved_metadata_test.rs"]
mod reserved_metadata_test;
