use ostrel_backend::types::DedupSpec;
use ostrel_gateway_proto::identifiers::OpId;

use super::{hex, record_name};

#[test]
fn a_hash_is_written_as_64_lower_case_hex_digits() {
    let mut hash = [0_u8; 32];
    hash[0] = 0xab;
    hash[31] = 0x0f;

    let text = hex(&hash);

    assert_eq!(text.len(), 64);
    assert!(text.starts_with("ab00"), "{text}");
    assert!(text.ends_with("000f"), "{text}");
}

#[test]
fn a_record_is_named_by_its_op_scope_and_key() {
    let op: OpId = "acme.orders.v1.Orders/Create".parse().unwrap();
    let spec = DedupSpec {
        scope_hash: [1; 32],
        key_hash: [2; 32],
        request_hash: [3; 32],
    };

    assert_eq!(
        record_name(&op, &spec),
        format!(
            "acme.orders.v1.Orders/Create:{}:{}",
            "01".repeat(32),
            "02".repeat(32)
        )
    );
}
