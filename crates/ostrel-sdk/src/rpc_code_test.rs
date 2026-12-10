use super::*;

const WIRE: [(i32, RpcCode, &str, bool); 17] = [
    (0, RpcCode::Ok, "OK", false),
    (1, RpcCode::Cancelled, "CANCELLED", true),
    (2, RpcCode::Unknown, "UNKNOWN", true),
    (3, RpcCode::InvalidArgument, "INVALID_ARGUMENT", false),
    (4, RpcCode::DeadlineExceeded, "DEADLINE_EXCEEDED", true),
    (5, RpcCode::NotFound, "NOT_FOUND", false),
    (6, RpcCode::AlreadyExists, "ALREADY_EXISTS", false),
    (7, RpcCode::PermissionDenied, "PERMISSION_DENIED", false),
    (8, RpcCode::ResourceExhausted, "RESOURCE_EXHAUSTED", true),
    (9, RpcCode::FailedPrecondition, "FAILED_PRECONDITION", false),
    (10, RpcCode::Aborted, "ABORTED", true),
    (11, RpcCode::OutOfRange, "OUT_OF_RANGE", false),
    (12, RpcCode::Unimplemented, "UNIMPLEMENTED", false),
    (13, RpcCode::Internal, "INTERNAL", true),
    (14, RpcCode::Unavailable, "UNAVAILABLE", true),
    (15, RpcCode::DataLoss, "DATA_LOSS", false),
    (16, RpcCode::Unauthenticated, "UNAUTHENTICATED", false),
];

#[test]
fn every_wire_value_the_protocol_defines_is_its_own_status() {
    for (wire, code, _, _) in WIRE {
        assert_eq!(RpcCode::from_wire(wire), code, "wire value {wire}");
    }
}

#[test]
fn every_status_writes_the_wire_value_it_was_read_from() {
    for (wire, code, _, _) in WIRE {
        assert_eq!(code.to_wire(), wire, "{code:?}");
    }
}

#[test]
fn every_status_is_named_as_the_spec_names_it() {
    for (_, code, name, _) in WIRE {
        assert_eq!(code.as_str_name(), name);
        assert_eq!(code.to_string(), name);
    }
}

#[test]
fn a_wire_value_no_status_has_is_unknown() {
    for wire in [17, 99, -1, i32::MIN, i32::MAX] {
        assert_eq!(
            RpcCode::from_wire(wire),
            RpcCode::Unknown,
            "wire value {wire}"
        );
    }
}

#[test]
fn a_status_is_transient_exactly_when_another_attempt_may_succeed() {
    for (_, code, _, transient) in WIRE {
        assert_eq!(code.is_transient(), transient, "{code:?}");
    }
}

#[test]
fn every_status_of_the_transport_maps_to_the_status_of_the_same_wire_value() {
    for (wire, code, _, _) in WIRE {
        assert_eq!(
            RpcCode::of(tonic::Code::from_i32(wire)),
            code,
            "wire value {wire}"
        );
    }
}
