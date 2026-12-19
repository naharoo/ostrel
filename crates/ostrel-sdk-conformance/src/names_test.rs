use h2::Reason;

use super::{grpc_code, reason_name, reason_named};

#[test]
fn every_http2_error_code_has_the_name_the_rfc_gives_it_and_reads_back() {
    let all = [
        (0_u32, "NO_ERROR"),
        (1, "PROTOCOL_ERROR"),
        (2, "INTERNAL_ERROR"),
        (3, "FLOW_CONTROL_ERROR"),
        (4, "SETTINGS_TIMEOUT"),
        (5, "STREAM_CLOSED"),
        (6, "FRAME_SIZE_ERROR"),
        (7, "REFUSED_STREAM"),
        (8, "CANCEL"),
        (9, "COMPRESSION_ERROR"),
        (10, "CONNECT_ERROR"),
        (11, "ENHANCE_YOUR_CALM"),
        (12, "INADEQUATE_SECURITY"),
        (13, "HTTP_1_1_REQUIRED"),
    ];
    for (number, name) in all {
        let reason = Reason::from(number);
        assert_eq!(reason_name(reason), name);
        assert_eq!(reason_named(name), Some(reason));
    }
}

#[test]
fn a_code_the_rfc_does_not_define_is_named_by_its_number() {
    assert_eq!(reason_name(Reason::from(99_u32)), "99");
    assert_eq!(reason_named("99"), None);
    assert_eq!(reason_named("refused_stream"), None);
    assert_eq!(reason_named(""), None);
}

#[test]
fn every_grpc_status_has_its_code() {
    let all = [
        ("OK", 0),
        ("CANCELLED", 1),
        ("UNKNOWN", 2),
        ("INVALID_ARGUMENT", 3),
        ("DEADLINE_EXCEEDED", 4),
        ("NOT_FOUND", 5),
        ("ALREADY_EXISTS", 6),
        ("PERMISSION_DENIED", 7),
        ("RESOURCE_EXHAUSTED", 8),
        ("FAILED_PRECONDITION", 9),
        ("ABORTED", 10),
        ("OUT_OF_RANGE", 11),
        ("UNIMPLEMENTED", 12),
        ("INTERNAL", 13),
        ("UNAVAILABLE", 14),
        ("DATA_LOSS", 15),
        ("UNAUTHENTICATED", 16),
    ];
    for (name, code) in all {
        assert_eq!(grpc_code(name), Some(code), "{name}");
    }
    assert_eq!(grpc_code("unavailable"), None);
    assert_eq!(grpc_code("NOPE"), None);
}
