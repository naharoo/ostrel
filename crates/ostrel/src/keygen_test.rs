use serde_json::json;

use super::*;

/// A fill that writes the byte of its position, so the generated key is the same in every run.
fn counted(buffer: &mut [u8]) -> Result<(), RandomUnavailable> {
    for (position, byte) in buffer.iter_mut().enumerate() {
        *byte = u8::try_from(position % 256).unwrap_or_default();
    }
    Ok(())
}

#[test]
fn a_payload_keys_document_holds_one_active_master_key_of_thirty_two_bytes() {
    let document = payload_keys_document(&counted).expect("the key generates");

    assert_eq!(
        document,
        json!({"keys": [{
            "id": "pk-630dcd29",
            "status": "active",
            "key": "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=",
        }]})
    );
}

#[test]
fn a_master_key_is_named_after_the_key_it_holds() {
    let one = payload_keys_document(&counted).expect("the key generates");
    let other = payload_keys_document(&|buffer| {
        buffer.fill(0xff);
        Ok(())
    })
    .expect("the key generates");

    assert_ne!(one["keys"][0]["id"], other["keys"][0]["id"]);
}

#[test]
fn a_payload_key_is_refused_when_the_system_has_no_randomness() {
    let error = payload_keys_document(&|_| Err(RandomUnavailable)).expect_err("nothing to fill it");

    assert_eq!(error, KeygenRefused::RandomUnavailable);
}

#[test]
fn a_payload_key_has_no_signing_algorithm() {
    let error = keys_document(KeyKind::Payload, Some(TokenSigningAlgorithm::EdDsa))
        .expect_err("--alg belongs to a signing key");

    assert_eq!(error, KeygenRefused::AlgorithmWithoutSigningKey);
    assert_eq!(
        error.to_string(),
        "--alg names the algorithm of a signing key; a payload key has none"
    );
}

#[test]
fn a_signing_keys_document_holds_the_generated_key_as_its_only_entry() {
    let document = keys_document(KeyKind::Signing, None).expect("the key generates");
    let printed: serde_json::Value = serde_json::from_str(&document).expect("the document is json");

    assert_eq!(
        printed["keys"].as_array().map(Vec::len),
        Some(1),
        "one key is generated"
    );
    assert_eq!(printed["keys"][0]["status"], json!("active"));
}
