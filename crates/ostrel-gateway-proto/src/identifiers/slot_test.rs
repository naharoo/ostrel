use proptest::prelude::*;

use super::*;

const V7_TEXT: &str = "0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

fn call_id() -> CallId {
    format!("c_{V7_TEXT}").parse().unwrap()
}

fn slot(value: u16) -> Slot {
    Slot::new(value).unwrap()
}

#[test]
fn there_are_one_thousand_and_twenty_four_slots() {
    assert_eq!(SLOT_COUNT, 1024);
}

#[test]
fn the_first_and_the_last_slot_exist() {
    assert_eq!(slot(0).get(), 0);
    assert_eq!(slot(1023).get(), 1023);
    assert_eq!(Slot::HOME, slot(0));
}

#[test]
fn a_slot_past_the_last_is_refused() {
    assert_eq!(Slot::new(1024), Err(SlotError::OutOfRange { found: 1024 }));
    assert_eq!(
        Slot::new(u16::MAX),
        Err(SlotError::OutOfRange { found: u16::MAX })
    );
}

#[test]
fn the_slot_of_a_key_hash_is_its_first_ten_bits() {
    let hash = |first: u8, second: u8| {
        let mut hash = [0xAB; 32];
        hash[0] = first;
        hash[1] = second;
        hash
    };
    assert_eq!(Slot::of_key_hash(&hash(0x00, 0x00)), slot(0));
    assert_eq!(Slot::of_key_hash(&hash(0x04, 0x00)), slot(0));
    assert_eq!(Slot::of_key_hash(&hash(0x01, 0x23)), slot(0x123));
    assert_eq!(Slot::of_key_hash(&hash(0x03, 0xFF)), slot(1023));
    assert_eq!(Slot::of_key_hash(&hash(0xFF, 0xFF)), slot(1023));
}

#[test]
fn the_slot_of_a_key_hash_ignores_the_rest_of_the_hash() {
    let mut other = [0x00; 32];
    other[0] = 0x01;
    other[1] = 0x23;
    assert_eq!(Slot::of_key_hash(&other), slot(0x123));
}

#[test]
fn a_call_id_is_built_in_the_slot_it_is_asked_for() {
    for value in [0, 1, 511, 512, 1022, 1023] {
        assert_eq!(CallId::generate_in(slot(value)).slot(), slot(value));
    }
}

#[test]
fn a_generated_call_id_has_a_slot_below_the_slot_count() {
    assert!(CallId::generate().slot().get() < SLOT_COUNT);
}

#[test]
fn a_call_id_in_a_slot_is_still_a_version_seven_id_of_the_rfc_variant() {
    for value in [0, 1023] {
        let id = CallId::generate_in(slot(value));
        assert_eq!(id.as_uuid().get_version_num(), 7);
        assert_eq!(id.as_uuid().get_variant(), uuid::Variant::RFC4122);
        assert_eq!(id.to_string().parse::<CallId>(), Ok(id));
    }
}

#[test]
fn the_slot_is_recovered_from_the_text_of_the_id_alone() {
    let id = CallId::generate_in(slot(777));
    assert_eq!(id.to_string().parse::<CallId>().unwrap().slot(), slot(777));
}

#[test]
fn placing_a_call_id_in_a_slot_changes_only_the_slot_bits() {
    let original = call_id();
    let placed = original.with_slot(slot(0x2A5));
    let (before, after) = (
        original.as_uuid().into_bytes(),
        placed.as_uuid().into_bytes(),
    );
    assert_eq!(before[..8].to_vec(), after[..8].to_vec());
    assert_eq!(before[8] & 0xFC, after[8] & 0xFC);
    assert_eq!(before[10..].to_vec(), after[10..].to_vec());
    assert_eq!(placed.slot(), slot(0x2A5));
}

#[test]
fn placing_a_call_id_in_a_slot_keeps_the_time_order_of_ids() {
    let earlier: CallId = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f".parse().unwrap();
    let later: CallId = "c_0192f8a4-7b3d-7000-8000-000000000000".parse().unwrap();
    assert!(earlier.with_slot(slot(1023)) < later.with_slot(slot(0)));
}

#[test]
fn the_slot_of_a_hand_written_id_is_read_from_its_random_bits() {
    let id: CallId = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f".parse().unwrap();
    assert_eq!(id.slot(), slot(0x3_00 | 0x10));
}

#[test]
fn a_slot_displays_as_its_number() {
    assert_eq!(slot(42).to_string(), "42");
}

proptest! {
    #[test]
    fn every_slot_round_trips_through_a_call_id(value in 0..SLOT_COUNT) {
        let id = CallId::generate_in(slot(value));
        prop_assert_eq!(id.slot(), slot(value));
        prop_assert_eq!(id.to_string().parse::<CallId>().unwrap().slot(), slot(value));
    }

    #[test]
    fn every_key_hash_lands_in_a_slot(bytes in proptest::array::uniform32(any::<u8>())) {
        prop_assert!(Slot::of_key_hash(&bytes).get() < SLOT_COUNT);
    }
}
