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
    assert_eq!(before[..14].to_vec(), after[..14].to_vec());
    assert_eq!(before[14] & 0xFC, after[14] & 0xFC);
    assert_eq!(after[14] & 0x03, 0b10);
    assert_eq!(after[15], 0xA5);
    assert_eq!(placed.slot(), slot(0x2A5));
}

#[test]
fn ids_the_generator_made_in_a_row_keep_their_order_whatever_slot_each_is_placed_in() {
    let made: Vec<CallId> = (0..5000).map(|_| CallId::generate()).collect();
    assert!(made.windows(2).all(|pair| pair[0] < pair[1]));

    let placed: Vec<CallId> = made
        .iter()
        .enumerate()
        .map(|(index, id)| id.with_slot(slot(if index % 2 == 0 { 1023 } else { 0 })))
        .collect();

    assert!(placed.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(
        made.iter()
            .zip(&placed)
            .all(|(id, moved)| id.as_uuid().into_bytes()[..14] == moved.as_uuid().into_bytes()[..14])
    );
}

#[test]
fn the_slot_bits_lie_beyond_the_counter_a_version_seven_generator_fills() {
    let counted: CallId = "c_0192f8a4-7b3c-7000-8000-000000000001".parse().unwrap();
    let counted_next: CallId = "c_0192f8a4-7b3c-7000-8001-000000000000".parse().unwrap();
    assert!(counted < counted_next);
    assert!(counted.with_slot(slot(1023)) < counted_next.with_slot(slot(0)));
}

#[test]
fn the_slot_of_the_first_and_the_last_slot_is_written_to_the_last_two_bytes() {
    let zero = call_id().with_slot(slot(0)).as_uuid().into_bytes();
    let last = call_id().with_slot(slot(1023)).as_uuid().into_bytes();
    assert_eq!((zero[14] & 0x03, zero[15]), (0, 0));
    assert_eq!((last[14] & 0x03, last[15]), (3, 0xFF));
}

#[test]
fn the_slot_of_a_key_is_the_first_ten_bits_of_the_sha256_of_its_bytes() {
    for (key, expected) in [
        ("", 944),
        ("order-1", 943),
        ("order-2", 350),
        ("order-3", 236),
        ("idempotency-key-a", 751),
        ("k", 596),
        ("a-key", 650),
    ] {
        assert_eq!(Slot::of_key(key.as_bytes()), slot(expected), "{key:?}");
    }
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
    assert_eq!(id.slot(), slot(0x26F));
}

#[test]
fn a_slot_displays_as_its_number() {
    assert_eq!(slot(42).to_string(), "42");
}

#[test]
fn every_slot_round_trips_through_a_call_id() {
    for value in 0..SLOT_COUNT {
        let id = CallId::generate_in(slot(value));
        assert_eq!(id.slot(), slot(value));
        assert_eq!(
            id.to_string().parse::<CallId>().unwrap().slot(),
            slot(value)
        );
    }
}

#[test]
fn every_key_hash_lands_in_a_slot() {
    for first in 0..=u8::MAX {
        for second in 0..=u8::MAX {
            let mut hash = [0; 32];
            hash[0] = first;
            hash[1] = second;
            assert!(Slot::of_key_hash(&hash).get() < SLOT_COUNT);
        }
    }
}
