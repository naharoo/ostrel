use super::*;

#[test]
fn the_bounds_are_the_sizes_the_specification_names() {
    assert_eq!(MAX_USER_TOKEN_BYTES, 8192);
    assert_eq!(MAX_TENANT_BYTES, 256);
    assert_eq!(MAX_IDENTITY_BYTES, 8192);
    assert_eq!(MAX_IDEMPOTENCY_KEY_BYTES, 256);
    assert_eq!(MAX_TRACE_CONTEXT_BYTES, 55 + 512 + 4096);
}

#[test]
fn a_trace_context_is_three_parts_each_with_a_bound_of_its_own() {
    assert_eq!(MAX_TRACEPARENT_BYTES, 55);
    assert_eq!(MAX_TRACESTATE_BYTES, 512);
    assert_eq!(MAX_BAGGAGE_BYTES, 4096);
}

#[test]
fn the_bounded_fields_total_the_bounds_and_what_frames_them() {
    assert_eq!(BOUNDED_FIELDS_BYTES, 8192 + 256 + 8192 + 256 + 4663 + 24);
}
