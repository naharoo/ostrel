use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::json;

use super::*;
use crate::{KeyDocument, MasterKeyStatus};

/// A fill that writes the byte of its position, so the generated key is the same in every run.
const COUNTED: Fill<'static> = &|buffer: &mut [u8]| {
    for (position, byte) in buffer.iter_mut().enumerate() {
        *byte = u8::try_from(position % 256).unwrap_or_default();
    }
    Ok(())
};

#[test]
fn a_generated_entry_is_one_active_master_key_of_thirty_two_bytes() {
    let entry = generate_master_key_entry(COUNTED).expect("the key generates");

    assert_eq!(
        serde_json::to_value(&entry).expect("serializes"),
        json!({
            "id": "pk-630dcd29",
            "status": "active",
            "key": "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=",
        })
    );
}

#[test]
fn the_entry_prints_its_fields_in_the_order_id_key_status() {
    let entry = generate_master_key_entry(COUNTED).expect("the key generates");

    assert_eq!(
        entry.to_json(),
        r#"{"id":"pk-630dcd29","key":"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=","status":"active"}"#
    );
}

#[test]
fn a_master_key_is_named_after_the_key_it_holds() {
    let one = generate_master_key_entry(COUNTED).expect("the key generates");
    let other = generate_master_key_entry(&|buffer| {
        buffer.fill(0xff);
        Ok(())
    })
    .expect("the key generates");

    assert_ne!(one.id, other.id);
    assert!(one.id.starts_with("pk-"));
    assert_eq!(one.id.len(), "pk-".len() + 8);
}

#[test]
fn an_entry_is_refused_when_the_system_has_no_randomness() {
    let error = generate_master_key_entry(&|_| Err(RandomUnavailable)).expect_err("nothing to fill it");

    assert_eq!(error, RandomUnavailable);
}

#[test]
fn a_document_of_a_generated_entry_is_one_the_static_provider_reads_with_that_key_active() {
    let entry = generate_master_key_entry(COUNTED).expect("the key generates");

    let document = KeyDocument::parse(&format!(r#"{{"keys":[{}]}}"#, entry.to_json())).expect("parses");

    assert_eq!(document.active_id(), entry.id);
    assert_eq!(document.active().status, MasterKeyStatus::Active);
    assert_eq!(
        BASE64.encode(document.active().bytes.as_bytes()),
        entry.key
    );
}

#[test]
fn the_system_fill_writes_random_bytes() {
    let mut first = [0u8; 32];
    let mut second = [0u8; 32];

    fill_from_system(&mut first).expect("the system generator works");
    fill_from_system(&mut second).expect("the system generator works");

    assert_ne!(first, second);
    assert_ne!(first, [0u8; 32]);
}
