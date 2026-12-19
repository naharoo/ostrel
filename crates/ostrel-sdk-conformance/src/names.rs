//! The names a scenario writes HTTP/2 error codes and gRPC statuses by.

use h2::Reason;

const REASONS: [(&str, Reason); 14] = [
    ("NO_ERROR", Reason::NO_ERROR),
    ("PROTOCOL_ERROR", Reason::PROTOCOL_ERROR),
    ("INTERNAL_ERROR", Reason::INTERNAL_ERROR),
    ("FLOW_CONTROL_ERROR", Reason::FLOW_CONTROL_ERROR),
    ("SETTINGS_TIMEOUT", Reason::SETTINGS_TIMEOUT),
    ("STREAM_CLOSED", Reason::STREAM_CLOSED),
    ("FRAME_SIZE_ERROR", Reason::FRAME_SIZE_ERROR),
    ("REFUSED_STREAM", Reason::REFUSED_STREAM),
    ("CANCEL", Reason::CANCEL),
    ("COMPRESSION_ERROR", Reason::COMPRESSION_ERROR),
    ("CONNECT_ERROR", Reason::CONNECT_ERROR),
    ("ENHANCE_YOUR_CALM", Reason::ENHANCE_YOUR_CALM),
    ("INADEQUATE_SECURITY", Reason::INADEQUATE_SECURITY),
    ("HTTP_1_1_REQUIRED", Reason::HTTP_1_1_REQUIRED),
];

const STATUSES: [&str; 17] = [
    "OK",
    "CANCELLED",
    "UNKNOWN",
    "INVALID_ARGUMENT",
    "DEADLINE_EXCEEDED",
    "NOT_FOUND",
    "ALREADY_EXISTS",
    "PERMISSION_DENIED",
    "RESOURCE_EXHAUSTED",
    "FAILED_PRECONDITION",
    "ABORTED",
    "OUT_OF_RANGE",
    "UNIMPLEMENTED",
    "INTERNAL",
    "UNAVAILABLE",
    "DATA_LOSS",
    "UNAUTHENTICATED",
];

/// The HTTP/2 error code `name` stands for.
pub fn reason_named(name: &str) -> Option<Reason> {
    let _ = (name, REASONS);
    None
}

/// The name of an HTTP/2 error code, or its number for one the RFC does not define.
pub fn reason_name(reason: Reason) -> String {
    let _ = reason;
    String::new()
}

/// The code of the gRPC status `name`.
pub fn grpc_code(name: &str) -> Option<u32> {
    let _ = (name, STATUSES);
    None
}

#[cfg(test)]
#[path = "names_test.rs"]
mod names_test;
