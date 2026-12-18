//! The UI's session: a stateless cookie that is encrypted and authenticated, and the CSRF token bound to it.
//!
//! The cookie holds the subject, the issuer, the mapped control attributes (never the ID token), the session's
//! start and end and a CSRF secret. Nothing is kept on the node: any node holding the key opens it, and the
//! roles are evaluated from the stored attributes on every request.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use ring::{hkdf, hmac};
use serde::{Deserialize, Serialize};

use crate::cel::{AttributeValue, Attributes};

const KEY_SALT: &[u8] = b"ostrel ui session key";
const SEAL_LABEL: &[u8] = b"cookie seal";
const CSRF_LABEL: &[u8] = b"csrf token";
const SESSION_AAD: &[u8] = b"ostrel ui session";
const LOGIN_AAD: &[u8] = b"ostrel ui login";
const CSRF_SECRET_BYTES: usize = 32;

/// The keys of the session cookie, derived from one secret: one seals the cookies, another signs the CSRF tokens.
pub struct SessionKey {
    seal: LessSafeKey,
    csrf: hmac::Key,
}

/// Why a secret is not a session key.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SessionKeyError {
    #[error("the session key is {length} bytes and must be at least {minimum}")]
    TooShort { length: usize, minimum: usize },
    #[error("the session key cannot be expanded into the keys of the cookie")]
    Derivation,
    #[error("the system random number generator failed")]
    RandomUnavailable,
}

/// Why a cookie is not a session, or a session is not a cookie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SessionError {
    #[error("the cookie is not a sealed session")]
    Malformed,
    #[error("the cookie does not open under this key")]
    Tampered,
    #[error("the session has ended")]
    Expired,
    #[error("the cookie would be {length} bytes and may be at most {maximum}")]
    TooLarge { length: usize, maximum: usize },
    #[error("the system random number generator failed")]
    RandomUnavailable,
}

/// A person signed in.
#[derive(Clone, PartialEq, Eq)]
pub struct Session {
    pub subject: String,
    /// The `iss` of the issuer that signed the person in.
    pub issuer: String,
    /// The control attributes the issuer's mapping made of the ID token.
    pub attributes: Attributes,
    pub started: SystemTime,
    pub ends: SystemTime,
    csrf_secret: [u8; CSRF_SECRET_BYTES],
}

/// A login begun and not yet answered: what the callback is checked against. It travels in a cookie of its own
/// so that no node keeps it.
#[derive(Clone, PartialEq, Eq)]
pub struct PendingLogin {
    pub state: String,
    pub nonce: String,
    pub verifier: String,
    /// A path of the UI the person is sent to once signed in.
    pub return_to: String,
    pub expires: SystemTime,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Session")
            .field("subject", &self.subject)
            .field("issuer", &self.issuer)
            .field("attributes", &self.attributes)
            .field("started", &self.started)
            .field("ends", &self.ends)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for PendingLogin {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PendingLogin")
            .field("return_to", &self.return_to)
            .field("expires", &self.expires)
            .finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "t", content = "v")]
enum StoredAttribute {
    S(String),
    L(Vec<String>),
    B(bool),
    I(i64),
}

#[derive(Serialize, Deserialize)]
struct StoredSession {
    sub: String,
    iss: String,
    attrs: BTreeMap<String, StoredAttribute>,
    start: u64,
    end: u64,
    csrf: String,
}

#[derive(Serialize, Deserialize)]
struct StoredLogin {
    state: String,
    nonce: String,
    verifier: String,
    to: String,
    end: u64,
}

impl SessionKey {
    pub const MIN_SECRET_BYTES: usize = 32;

    /// The most a sealed cookie may hold.
    pub const MAX_COOKIE_BYTES: usize = 4096;

    /// The keys a secret of at least [`Self::MIN_SECRET_BYTES`] bytes makes.
    pub fn from_secret(secret: &[u8]) -> Result<Self, SessionKeyError> {
        if secret.len() < Self::MIN_SECRET_BYTES {
            return Err(SessionKeyError::TooShort {
                length: secret.len(),
                minimum: Self::MIN_SECRET_BYTES,
            });
        }
        let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, KEY_SALT).extract(secret);
        let sealing = prk
            .expand(&[SEAL_LABEL], &AES_256_GCM)
            .map_err(|_unspecified| SessionKeyError::Derivation)?;
        let signing = prk
            .expand(&[CSRF_LABEL], hmac::HMAC_SHA256)
            .map_err(|_unspecified| SessionKeyError::Derivation)?;
        Ok(Self {
            seal: LessSafeKey::new(UnboundKey::from(sealing)),
            csrf: hmac::Key::from(signing),
        })
    }

    /// A key of random bytes, which no other node and no later run of this one has: its cookies end with the
    /// process.
    pub fn random() -> Result<Self, SessionKeyError> {
        let mut secret = [0_u8; Self::MIN_SECRET_BYTES];
        SystemRandom::new()
            .fill(&mut secret)
            .map_err(|_unspecified| SessionKeyError::RandomUnavailable)?;
        Self::from_secret(&secret)
    }

    /// A session of `subject`, signed in by `issuer` at `now`, which ends `ttl` later.
    pub fn begin(
        &self,
        subject: &str,
        issuer: &str,
        attributes: Attributes,
        now: SystemTime,
        ttl: Duration,
    ) -> Result<Session, SessionError> {
        let mut csrf_secret = [0_u8; CSRF_SECRET_BYTES];
        SystemRandom::new()
            .fill(&mut csrf_secret)
            .map_err(|_unspecified| SessionError::RandomUnavailable)?;
        Ok(Session {
            subject: subject.to_owned(),
            issuer: issuer.to_owned(),
            attributes,
            started: seconds_floor(now),
            ends: seconds_floor(now) + ttl,
            csrf_secret,
        })
    }

    /// The cookie value that holds `session`.
    pub fn seal(&self, session: &Session) -> Result<String, SessionError> {
        let stored = StoredSession {
            sub: session.subject.clone(),
            iss: session.issuer.clone(),
            attrs: session
                .attributes
                .iter()
                .map(|(name, value)| (name.clone(), stored_attribute(value)))
                .collect(),
            start: epoch_seconds(session.started),
            end: epoch_seconds(session.ends),
            csrf: URL_SAFE_NO_PAD.encode(session.csrf_secret),
        };
        self.seal_json(&stored, SESSION_AAD)
    }

    /// The session a cookie value holds, while it lasts at `now`.
    pub fn open(&self, cookie: &str, now: SystemTime) -> Result<Session, SessionError> {
        let stored: StoredSession = self.open_json(cookie, SESSION_AAD)?;
        let secret = URL_SAFE_NO_PAD
            .decode(&stored.csrf)
            .ok()
            .and_then(|bytes| <[u8; CSRF_SECRET_BYTES]>::try_from(bytes).ok())
            .ok_or(SessionError::Malformed)?;
        if epoch_seconds(now) >= stored.end {
            return Err(SessionError::Expired);
        }
        Ok(Session {
            subject: stored.sub,
            issuer: stored.iss,
            attributes: stored
                .attrs
                .into_iter()
                .map(|(name, value)| (name, attribute_value(value)))
                .collect(),
            started: at(stored.start),
            ends: at(stored.end),
            csrf_secret: secret,
        })
    }

    /// The cookie value that holds a login begun.
    pub fn seal_pending(&self, pending: &PendingLogin) -> Result<String, SessionError> {
        self.seal_json(
            &StoredLogin {
                state: pending.state.clone(),
                nonce: pending.nonce.clone(),
                verifier: pending.verifier.clone(),
                to: pending.return_to.clone(),
                end: epoch_seconds(pending.expires),
            },
            LOGIN_AAD,
        )
    }

    /// The login a cookie value holds, until it expires at `now`.
    pub fn open_pending(
        &self,
        cookie: &str,
        now: SystemTime,
    ) -> Result<PendingLogin, SessionError> {
        let stored: StoredLogin = self.open_json(cookie, LOGIN_AAD)?;
        if epoch_seconds(now) >= stored.end {
            return Err(SessionError::Expired);
        }
        Ok(PendingLogin {
            state: stored.state,
            nonce: stored.nonce,
            verifier: stored.verifier,
            return_to: stored.to,
            expires: at(stored.end),
        })
    }

    /// The token a form or a request of `session` carries to show it came from a page the session was served.
    pub fn csrf_token(&self, session: &Session) -> String {
        URL_SAFE_NO_PAD.encode(hmac::sign(&self.csrf, &session.csrf_secret))
    }

    /// Whether `token` is the CSRF token of `session`, compared without telling where it differs.
    pub fn csrf_matches(&self, session: &Session, token: &str) -> bool {
        URL_SAFE_NO_PAD
            .decode(token)
            .is_ok_and(|given| hmac::verify(&self.csrf, &session.csrf_secret, &given).is_ok())
    }

    fn seal_json<T: Serialize>(&self, value: &T, aad: &[u8]) -> Result<String, SessionError> {
        let mut nonce = [0_u8; NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_unspecified| SessionError::RandomUnavailable)?;
        let mut sealed = serde_json::to_vec(value).map_err(|_error| SessionError::Malformed)?;
        self.seal
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(aad),
                &mut sealed,
            )
            .map_err(|_unspecified| SessionError::Malformed)?;
        let mut cookie = nonce.to_vec();
        cookie.append(&mut sealed);
        let cookie = URL_SAFE_NO_PAD.encode(cookie);
        if cookie.len() > Self::MAX_COOKIE_BYTES {
            return Err(SessionError::TooLarge {
                length: cookie.len(),
                maximum: Self::MAX_COOKIE_BYTES,
            });
        }
        Ok(cookie)
    }

    fn open_json<T: for<'de> Deserialize<'de>>(
        &self,
        cookie: &str,
        aad: &[u8],
    ) -> Result<T, SessionError> {
        let bytes = URL_SAFE_NO_PAD
            .decode(cookie)
            .map_err(|_error| SessionError::Malformed)?;
        let tag_len = AES_256_GCM.tag_len();
        if bytes.len() < NONCE_LEN + tag_len {
            return Err(SessionError::Malformed);
        }
        let (nonce, sealed) = bytes.split_at(NONCE_LEN);
        let nonce = Nonce::try_assume_unique_for_key(nonce)
            .map_err(|_unspecified| SessionError::Malformed)?;
        let mut opened = sealed.to_vec();
        let plain = self
            .seal
            .open_in_place(nonce, Aad::from(aad), &mut opened)
            .map_err(|_unspecified| SessionError::Tampered)?;
        serde_json::from_slice(plain).map_err(|_error| SessionError::Malformed)
    }
}

fn stored_attribute(value: &AttributeValue) -> StoredAttribute {
    match value {
        AttributeValue::String(text) => StoredAttribute::S(text.clone()),
        AttributeValue::StringList(list) => StoredAttribute::L(list.clone()),
        AttributeValue::Bool(flag) => StoredAttribute::B(*flag),
        AttributeValue::Int(number) => StoredAttribute::I(*number),
    }
}

fn attribute_value(stored: StoredAttribute) -> AttributeValue {
    match stored {
        StoredAttribute::S(text) => AttributeValue::String(text),
        StoredAttribute::L(list) => AttributeValue::StringList(list),
        StoredAttribute::B(flag) => AttributeValue::Bool(flag),
        StoredAttribute::I(number) => AttributeValue::Int(number),
    }
}

fn epoch_seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

fn seconds_floor(time: SystemTime) -> SystemTime {
    at(epoch_seconds(time))
}

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

#[cfg(test)]
#[path = "session_test.rs"]
mod session_test;
