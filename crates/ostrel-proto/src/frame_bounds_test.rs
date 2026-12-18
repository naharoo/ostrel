use super::*;

#[test]
fn the_bounds_are_the_sizes_the_specification_names() {
    assert_eq!(MAX_USER_TOKEN_BYTES, 4096);
    assert_eq!(MAX_TENANT_BYTES, 256);
    assert_eq!(MAX_IDENTITY_BYTES, 4096);
    assert_eq!(MAX_IDEMPOTENCY_KEY_BYTES, 256);
    assert_eq!(MAX_TRACE_CONTEXT_BYTES, 55 + 512 + 4096);
}

#[test]
fn the_bounded_fields_total_every_bound_a_frame_may_hold_at_once() {
    assert_eq!(
        BOUNDED_FIELDS_BYTES,
        (MAX_USER_TOKEN_BYTES
            + MAX_TENANT_BYTES
            + MAX_IDENTITY_BYTES
            + MAX_IDEMPOTENCY_KEY_BYTES
            + MAX_TRACE_CONTEXT_BYTES) as u64
    );
}
