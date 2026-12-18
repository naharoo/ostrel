use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use ostrel_backend::types::{DekId, KeyProviderKind, WrappedDek};
use ostrel_config::DekScope as Granularity;
use serde_json::json;

use super::*;
use crate::{DekPlain, DekScope, ProviderError};

const WRAP_LEN: usize = 12 + 32 + 16;

fn provider(entries: &[(&str, &str, u8)]) -> StaticKeyProvider {
    let keys: Vec<_> = entries
        .iter()
        .map(|(id, status, byte)| {
            json!({"id": id, "status": status, "key": BASE64.encode([*byte; 32])})
        })
        .collect();
    StaticKeyProvider::from_document(&json!({ "keys": keys }).to_string())
        .expect("a valid document")
}

fn current() -> StaticKeyProvider {
    provider(&[("pk-new", "active", 1), ("pk-old", "decrypt_only", 2)])
}

async fn new_dek(provider: &StaticKeyProvider) -> (DekPlain, WrappedDek) {
    provider
        .new_dek(&DekScope::cluster())
        .await
        .expect("a DEK is made")
}

#[test]
fn the_static_provider_is_provider_one_and_keeps_one_dek_per_cluster() {
    assert_eq!(current().id(), 1);
    assert_eq!(StaticKeyProvider::GRANULARITY, Granularity::Cluster);
}

#[tokio::test]
async fn a_new_dek_is_wrapped_by_the_active_key_and_names_its_scope() {
    let scope = DekScope::of(Granularity::TenantOp, "acme", "a/B");
    let (_plain, wrapped) = current().new_dek(&scope).await.expect("a DEK is made");

    assert!(
        wrapped.dek_id.parse::<DekId>().is_ok(),
        "{}",
        wrapped.dek_id
    );
    assert_eq!(wrapped.provider, KeyProviderKind::Static as i32);
    assert_eq!(wrapped.master_key_id, "pk-new");
    assert_eq!(wrapped.wrapped_key.len(), WRAP_LEN);
    assert_eq!(
        (wrapped.tenant.as_str(), wrapped.op.as_str()),
        ("acme", "a/B")
    );
    assert!(wrapped.encryption_context.is_empty());
    assert_eq!(
        (wrapped.created_at_unix_us, wrapped.expires_at_unix_us),
        (0, 0)
    );
}

#[tokio::test]
async fn unwrapping_gives_back_the_key_that_was_made() {
    let provider = current();
    let (plain, wrapped) = new_dek(&provider).await;

    let unwrapped = provider.unwrap(&wrapped).await.expect("unwraps");

    assert_eq!(unwrapped.as_bytes(), plain.as_bytes());
}

#[tokio::test]
async fn a_dek_the_provider_wrapped_opens_under_ring_with_the_master_key_and_the_dek_id() {
    use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
    let (plain, wrapped) = new_dek(&current()).await;
    let (nonce, sealed) = wrapped.wrapped_key.split_at(12);
    let master = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &[1; 32]).expect("a 256-bit key"));
    let mut in_out = sealed.to_vec();

    let opened = master
        .open_in_place(
            Nonce::try_assume_unique_for_key(nonce).expect("a 12-byte nonce"),
            Aad::from(wrapped.dek_id.as_bytes()),
            &mut in_out,
        )
        .expect("ring opens what the provider wrapped");

    assert_eq!(opened, plain.as_bytes());
}

#[tokio::test]
async fn two_new_deks_have_different_ids_and_keys() {
    let provider = current();
    let (first, first_wrapped) = new_dek(&provider).await;
    let (second, second_wrapped) = new_dek(&provider).await;

    assert_ne!(first_wrapped.dek_id, second_wrapped.dek_id);
    assert_ne!(first.as_bytes(), second.as_bytes());
    assert_ne!(first_wrapped.wrapped_key, second_wrapped.wrapped_key);
}

#[tokio::test]
async fn a_decrypt_only_key_unwraps_what_it_once_wrapped_and_never_wraps_again() {
    let (plain, wrapped) = new_dek(&provider(&[("pk-old", "active", 2)])).await;
    let rotated = current();

    let unwrapped = rotated
        .unwrap(&wrapped)
        .await
        .expect("the old key still unwraps");
    let (_fresh, fresh_wrapped) = new_dek(&rotated).await;

    assert_eq!(wrapped.master_key_id, "pk-old");
    assert_eq!(unwrapped.as_bytes(), plain.as_bytes());
    assert_eq!(fresh_wrapped.master_key_id, "pk-new");
}

#[tokio::test]
async fn a_dek_wrapped_by_a_key_the_document_no_longer_holds_is_refused_naming_the_key() {
    let (_plain, wrapped) = new_dek(&provider(&[("pk-old", "active", 2)])).await;

    let error = provider(&[("pk-new", "active", 1)])
        .unwrap(&wrapped)
        .await
        .map(|_| ())
        .expect_err("the key is gone");

    assert_eq!(
        error,
        ProviderError::UnknownMasterKey {
            id: "pk-old".to_owned()
        }
    );
}

#[tokio::test]
async fn a_wrapped_dek_moved_to_another_dek_id_is_refused() {
    let provider = current();
    let (_plain, mut wrapped) = new_dek(&provider).await;
    let original = wrapped.dek_id.clone();
    wrapped.dek_id = DekId::generate().to_string();

    let error = provider
        .unwrap(&wrapped)
        .await
        .map(|_| ())
        .expect_err("the id is the associated data");

    assert_eq!(
        error,
        ProviderError::UnwrapFailed {
            dek_id: wrapped.dek_id.clone()
        }
    );
    assert_ne!(original, wrapped.dek_id);
}

#[tokio::test]
async fn a_corrupt_wrap_is_refused_whichever_byte_changed() {
    let provider = current();
    let (_plain, wrapped) = new_dek(&provider).await;
    for position in [0, 12, WRAP_LEN - 1] {
        let mut corrupt = wrapped.clone();
        corrupt.wrapped_key[position] ^= 1;

        assert_eq!(
            provider.unwrap(&corrupt).await.map(|_| ()),
            Err(ProviderError::UnwrapFailed {
                dek_id: wrapped.dek_id.clone()
            }),
            "byte {position}"
        );
    }
}

#[tokio::test]
async fn a_wrap_shorter_than_a_nonce_and_a_tag_is_malformed() {
    let provider = current();
    let (_plain, mut wrapped) = new_dek(&provider).await;
    for length in [0, 1, 27] {
        wrapped.wrapped_key.truncate(length);

        assert_eq!(
            provider.unwrap(&wrapped).await.map(|_| ()),
            Err(ProviderError::MalformedWrap {
                dek_id: wrapped.dek_id.clone()
            }),
            "{length} bytes"
        );
    }
}

#[tokio::test]
async fn a_dek_another_provider_wrapped_is_refused() {
    let provider = current();
    let (_plain, mut wrapped) = new_dek(&provider).await;
    wrapped.provider = KeyProviderKind::AwsKms as i32;

    assert_eq!(
        provider.unwrap(&wrapped).await.map(|_| ()),
        Err(ProviderError::WrongProvider {
            dek_id: wrapped.dek_id.clone(),
            found: KeyProviderKind::AwsKms as i32
        })
    );
}
