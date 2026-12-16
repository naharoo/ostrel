use std::collections::BTreeSet;
use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};

use crate::DekPlain;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MasterKeyStatus {
    Active,
    DecryptOnly,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDocument {
    keys: Vec<RawEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEntry {
    id: String,
    status: MasterKeyStatus,
    key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyDocumentError {
    #[error("the keys document is malformed: {message}")]
    Malformed { message: String },
    #[error("the keys document holds no active key")]
    NoActiveKey,
    #[error("the keys document holds more than one active key: {ids:?}")]
    MoreThanOneActiveKey { ids: Vec<String> },
    #[error("the keys document names the key {id} twice")]
    DuplicateId { id: String },
    #[error("a key of the keys document has no id")]
    EmptyId,
    #[error("the key {id} is not base64")]
    KeyNotBase64 { id: String },
    #[error("the key {id} is {len} bytes, not 32")]
    WrongKeyLength { id: String, len: usize },
}

/// A master key of the static key provider.
pub struct MasterKey {
    pub id: String,
    pub status: MasterKeyStatus,
    pub bytes: DekPlain,
}

impl fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MasterKey")
            .field("id", &self.id)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

/// The master keys of the static key provider: exactly one `active` key, which wraps, and any number of
/// `decrypt_only` keys, which only unwrap.
#[derive(Debug)]
pub struct KeyDocument {
    active: MasterKey,
    others: Vec<MasterKey>,
}

impl KeyDocument {
    pub fn parse(text: &str) -> Result<Self, KeyDocumentError> {
        let raw: RawDocument =
            serde_json::from_str(text).map_err(|error| KeyDocumentError::Malformed {
                message: error.to_string(),
            })?;
        let mut seen = BTreeSet::new();
        let mut keys = Vec::with_capacity(raw.keys.len());
        for entry in raw.keys {
            if entry.id.is_empty() {
                return Err(KeyDocumentError::EmptyId);
            }
            if !seen.insert(entry.id.clone()) {
                return Err(KeyDocumentError::DuplicateId { id: entry.id });
            }
            let decoded =
                BASE64
                    .decode(&entry.key)
                    .map_err(|_invalid| KeyDocumentError::KeyNotBase64 {
                        id: entry.id.clone(),
                    })?;
            let len = decoded.len();
            let bytes = <[u8; DekPlain::LEN]>::try_from(decoded).map_err(|_wrong| {
                KeyDocumentError::WrongKeyLength {
                    id: entry.id.clone(),
                    len,
                }
            })?;
            keys.push(MasterKey {
                id: entry.id,
                status: entry.status,
                bytes: DekPlain::from_bytes(bytes),
            });
        }
        let (actives, others): (Vec<MasterKey>, Vec<MasterKey>) = keys
            .into_iter()
            .partition(|key| key.status == MasterKeyStatus::Active);
        let mut actives = actives.into_iter();
        match (actives.next(), actives.next()) {
            (None, _none) => Err(KeyDocumentError::NoActiveKey),
            (Some(active), None) => Ok(Self { active, others }),
            (Some(first), Some(second)) => Err(KeyDocumentError::MoreThanOneActiveKey {
                ids: [first, second]
                    .into_iter()
                    .chain(actives)
                    .map(|key| key.id)
                    .collect(),
            }),
        }
    }

    /// The active key first, then the decrypt-only keys in the order of the document.
    pub fn keys(&self) -> Vec<&MasterKey> {
        std::iter::once(&self.active).chain(&self.others).collect()
    }

    pub const fn active(&self) -> &MasterKey {
        &self.active
    }

    pub fn active_id(&self) -> &str {
        &self.active.id
    }

    pub fn get(&self, id: &str) -> Option<&MasterKey> {
        self.keys().into_iter().find(|key| key.id == id)
    }
}

#[cfg(test)]
#[path = "key_document_test.rs"]
mod key_document_test;
