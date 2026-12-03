use super::*;

#[test]
fn the_system_random_source_fills_bytes() {
    let mut bytes = [0u8; 16];

    (RandomSource::SYSTEM.fill)(&mut bytes).unwrap();

    assert_ne!(bytes, [0u8; 16]);
}
