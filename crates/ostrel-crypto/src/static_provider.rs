use async_trait::async_trait;
use ostrel_backend::types::{DekId, KeyProviderKind, WrappedDek};
use ostrel_config::DekScope as Granularity;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom as _, SystemRandom};
use zeroize::Zeroizing;

use crate::{
    DekPlain, DekScope, KeyDocument, KeyDocumentError, KeyProvider, ProviderError, ProviderId,
};

const TAG_LEN: usize = 16;

/// A key provider whose master keys come from a document the operator holds. It wraps with the active key and
/// unwraps with any.
#[derive(Debug)]
pub struct StaticKeyProvider {
    keys: KeyDocument,
}

impl StaticKeyProvider {
    /// A static key provider has no key service to ask per tenant, so its DEKs serve the whole cluster.
    pub const GRANULARITY: Granularity = Granularity::Cluster;

    pub fn from_document(text: &str) -> Result<Self, KeyDocumentError> {
        Ok(Self {
            keys: KeyDocument::parse(text)?,
        })
    }
}

fn master_cipher(key: &DekPlain) -> Result<LessSafeKey, ProviderError> {
    UnboundKey::new(&AES_256_GCM, key.as_bytes())
        .map(LessSafeKey::new)
        .map_err(|_refused| ProviderError::WrapFailed)
}

#[async_trait]
impl KeyProvider for StaticKeyProvider {
    fn id(&self) -> u8 {
        ProviderId::Static.as_u8()
    }

    async fn new_dek(&self, scope: &DekScope) -> Result<(DekPlain, WrappedDek), ProviderError> {
        let dek = DekPlain::generate()?;
        let dek_id = DekId::generate().to_string();
        let master = self.keys.active();
        let mut nonce = [0u8; NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_unavailable| crate::RandomUnavailable)?;
        let mut sealed = Zeroizing::new(dek.as_bytes().to_vec());
        master_cipher(&master.bytes)?
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(dek_id.as_bytes()),
                &mut *sealed,
            )
            .map_err(|_refused| ProviderError::WrapFailed)?;
        let mut wrapped_key = nonce.to_vec();
        wrapped_key.extend_from_slice(&sealed);
        let wrapped = WrappedDek {
            dek_id,
            provider: KeyProviderKind::Static as i32,
            master_key_id: master.id.clone(),
            wrapped_key,
            encryption_context: std::collections::HashMap::new(),
            tenant: scope.tenant().to_owned(),
            op: scope.op().to_owned(),
            created_at_unix_us: 0,
            expires_at_unix_us: 0,
        };
        Ok((dek, wrapped))
    }

    async fn unwrap(&self, w: &WrappedDek) -> Result<DekPlain, ProviderError> {
        let dek_id = || w.dek_id.clone();
        if w.provider != KeyProviderKind::Static as i32 {
            return Err(ProviderError::WrongProvider {
                dek_id: dek_id(),
                found: w.provider,
            });
        }
        let master =
            self.keys
                .get(&w.master_key_id)
                .ok_or_else(|| ProviderError::UnknownMasterKey {
                    id: w.master_key_id.clone(),
                })?;
        let (nonce, sealed) = w
            .wrapped_key
            .split_at_checked(NONCE_LEN)
            .filter(|(_nonce, sealed)| sealed.len() >= TAG_LEN)
            .ok_or_else(|| ProviderError::MalformedWrap { dek_id: dek_id() })?;
        let nonce = <[u8; NONCE_LEN]>::try_from(nonce)
            .map_err(|_short| ProviderError::MalformedWrap { dek_id: dek_id() })?;
        let mut in_out = Zeroizing::new(sealed.to_vec());
        let plain = master_cipher(&master.bytes)?
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(w.dek_id.as_bytes()),
                &mut in_out,
            )
            .map_err(|_refused| ProviderError::UnwrapFailed { dek_id: dek_id() })?;
        let bytes = <[u8; DekPlain::LEN]>::try_from(&*plain)
            .map_err(|_wrong| ProviderError::UnwrapFailed { dek_id: dek_id() })?;
        Ok(DekPlain::from_bytes(bytes))
    }
}

#[cfg(test)]
#[path = "static_provider_test.rs"]
mod static_provider_test;
