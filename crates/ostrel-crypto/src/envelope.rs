use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom as _, SystemRandom};

use crate::DekPlain;

const VERSION: u8 = 1;
const TAG_LEN: usize = 16;
const FIXED_HEADER: usize = 3;
const ASSOCIATED_DATA_TAG: &str = "ostrel-v1";

/// What a sealed payload is, bound into its associated data so that a ciphertext cannot be read as another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Request,
    Result,
    AppError,
    ItemUp,
    ItemDown,
    Metadata,
    Forward,
    Token,
    UserAttributes,
}

impl Purpose {
    pub const ALL: [Self; 9] = [
        Self::Request,
        Self::Result,
        Self::AppError,
        Self::ItemUp,
        Self::ItemDown,
        Self::Metadata,
        Self::Forward,
        Self::Token,
        Self::UserAttributes,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Result => "result",
            Self::AppError => "app_error",
            Self::ItemUp => "item_up",
            Self::ItemDown => "item_down",
            Self::Metadata => "metadata",
            Self::Forward => "forward",
            Self::Token => "token",
            Self::UserAttributes => "user_attributes",
        }
    }
}

/// The key provider that wrapped the DEK an envelope names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderId {
    Static,
    AwsKms,
}

impl ProviderId {
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Static => 1,
            Self::AwsKms => 2,
        }
    }

    pub(crate) const fn from_u8(byte: u8) -> Option<Self> {
        match byte {
            1 => Some(Self::Static),
            2 => Some(Self::AwsKms),
            _ => None,
        }
    }
}

/// Where a payload belongs: the associated data of its envelope. `seq` is the stream item's sequence, or 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnvelopeContext<'a> {
    pub call_id: &'a str,
    pub op_id: &'a str,
    pub purpose: Purpose,
    pub seq: u64,
}

impl EnvelopeContext<'_> {
    fn associated_data(&self) -> Vec<u8> {
        let Self {
            call_id,
            op_id,
            purpose,
            seq,
        } = self;
        format!(
            "{ASSOCIATED_DATA_TAG}\0{call_id}\0{op_id}\0{}\0{seq}",
            purpose.name()
        )
        .into_bytes()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SealError {
    #[error("a dek_id of {len} bytes does not fit the envelope's one-byte length")]
    DekIdTooLong { len: usize },
    #[error("a dek_id is never empty")]
    EmptyDekId,
    #[error("the system random number generator failed")]
    Random,
    #[error("the cipher refused the payload")]
    Cipher,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EnvelopeError {
    #[error("the envelope is shorter than its header and tag")]
    Truncated,
    #[error("envelope version {found} is not supported")]
    UnsupportedVersion { found: u8 },
    #[error("provider byte {found} names no key provider")]
    UnknownProvider { found: u8 },
    #[error("the envelope names an empty dek_id")]
    EmptyDekId,
    #[error("the envelope's dek_id is not UTF-8")]
    DekIdNotUtf8,
    #[error("the payload does not authenticate for this key and place")]
    AuthenticationFailed,
}

fn cipher(key: &DekPlain) -> Result<LessSafeKey, SealError> {
    UnboundKey::new(&AES_256_GCM, key.as_bytes())
        .map(LessSafeKey::new)
        .map_err(|_refused| SealError::Cipher)
}

/// Seals `plaintext` as `version | provider | dek_id_len | dek_id | nonce | ciphertext || tag`.
pub fn seal(
    key: &DekPlain,
    provider: ProviderId,
    dek_id: &str,
    ctx: &EnvelopeContext<'_>,
    plaintext: &[u8],
) -> Result<Vec<u8>, SealError> {
    if dek_id.is_empty() {
        return Err(SealError::EmptyDekId);
    }
    let dek_id_len = u8::try_from(dek_id.len())
        .map_err(|_too_long| SealError::DekIdTooLong { len: dek_id.len() })?;
    let mut nonce = [0u8; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_unavailable| SealError::Random)?;
    let mut out =
        Vec::with_capacity(FIXED_HEADER + dek_id.len() + NONCE_LEN + plaintext.len() + TAG_LEN);
    out.extend_from_slice(&[VERSION, provider.as_u8(), dek_id_len]);
    out.extend_from_slice(dek_id.as_bytes());
    out.extend_from_slice(&nonce);
    let body_at = out.len();
    out.extend_from_slice(plaintext);
    let mut body = out.split_off(body_at);
    cipher(key)?
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(ctx.associated_data()),
            &mut body,
        )
        .map_err(|_refused| SealError::Cipher)?;
    out.extend_from_slice(&body);
    Ok(out)
}

/// A sealed payload taken apart: enough to choose the key, which then opens it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Envelope<'a> {
    provider: ProviderId,
    dek_id: &'a str,
    nonce: [u8; NONCE_LEN],
    sealed: &'a [u8],
}

impl<'a> Envelope<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, EnvelopeError> {
        let [version, provider, dek_id_len, rest @ ..] = bytes else {
            return Err(EnvelopeError::Truncated);
        };
        if *version != VERSION {
            return Err(EnvelopeError::UnsupportedVersion { found: *version });
        }
        let provider = ProviderId::from_u8(*provider)
            .ok_or(EnvelopeError::UnknownProvider { found: *provider })?;
        let dek_id_len = usize::from(*dek_id_len);
        if dek_id_len == 0 {
            return Err(EnvelopeError::EmptyDekId);
        }
        let (dek_id, rest) = rest
            .split_at_checked(dek_id_len)
            .ok_or(EnvelopeError::Truncated)?;
        let (nonce, sealed) = rest
            .split_at_checked(NONCE_LEN)
            .ok_or(EnvelopeError::Truncated)?;
        if sealed.len() < TAG_LEN {
            return Err(EnvelopeError::Truncated);
        }
        let nonce =
            <[u8; NONCE_LEN]>::try_from(nonce).map_err(|_short| EnvelopeError::Truncated)?;
        let dek_id = std::str::from_utf8(dek_id).map_err(|_invalid| EnvelopeError::DekIdNotUtf8)?;
        Ok(Self {
            provider,
            dek_id,
            nonce,
            sealed,
        })
    }

    pub const fn provider(&self) -> ProviderId {
        self.provider
    }

    pub const fn dek_id(&self) -> &'a str {
        self.dek_id
    }

    pub fn open(
        &self,
        key: &DekPlain,
        ctx: &EnvelopeContext<'_>,
    ) -> Result<Vec<u8>, EnvelopeError> {
        let mut in_out = self.sealed.to_vec();
        let plaintext_len = cipher(key)
            .map_err(|_refused| EnvelopeError::AuthenticationFailed)?
            .open_in_place(
                Nonce::assume_unique_for_key(self.nonce),
                Aad::from(ctx.associated_data()),
                &mut in_out,
            )
            .map_err(|_refused| EnvelopeError::AuthenticationFailed)?
            .len();
        in_out.truncate(plaintext_len);
        Ok(in_out)
    }
}

#[cfg(test)]
#[path = "envelope_test.rs"]
mod envelope_test;
