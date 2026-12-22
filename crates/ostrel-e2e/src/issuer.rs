//! A token issuer the control port trusts: a JWKS endpoint, and the tokens it signs.

use std::net::SocketAddr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::routing::get;
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64URL;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair as _};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use crate::node_config::CONTROL_AUDIENCE;

const KEY_ID: &str = "e2e-issuer";
/// The uncompressed-point marker that starts the public key ring hands out.
const UNCOMPRESSED_POINT: u8 = 0x04;
const COORDINATE_BYTES: usize = 32;

/// Why the issuer cannot start or sign.
#[derive(Debug, thiserror::Error)]
pub enum IssuerError {
    #[error("the issuer's key cannot be made: {0}")]
    Key(String),
    #[error("the issuer cannot listen: {0}")]
    Listen(#[from] std::io::Error),
}

/// An issuer that signs control tokens and serves the key set that verifies them, until it is dropped.
pub struct Issuer {
    address: SocketAddr,
    key: EcdsaKeyPair,
    serving: JoinHandle<()>,
}

impl Issuer {
    pub async fn start() -> Result<Self, IssuerError> {
        Self::start_serving(Vec::new()).await
    }

    /// As [`Issuer::start`], with `also` entries in the key set beside the issuer's own: the keys of another signer
    /// whose tokens the control port is to verify with this key set.
    pub async fn start_serving(also: Vec<Value>) -> Result<Self, IssuerError> {
        let random = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &random)
            .map_err(|error| IssuerError::Key(error.to_string()))?;
        let key =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &random)
                .map_err(|error| IssuerError::Key(error.to_string()))?;
        let jwks = key_set(key.public_key().as_ref(), also)?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let app = Router::new().route("/jwks", get(move || std::future::ready(Json(jwks.clone()))));
        let serving = tokio::spawn(async move {
            if let Err(failed) = axum::serve(listener, app).await {
                tracing_free_report(&failed);
            }
        });
        Ok(Self {
            address,
            key,
            serving,
        })
    }

    /// The `iss` of the tokens, which is also where the key set lives.
    pub fn issuer(&self) -> String {
        format!("http://{}", self.address)
    }

    pub fn jwks_uri(&self) -> String {
        format!("http://{}/jwks", self.address)
    }

    /// A control token of `subject`, valid for an hour.
    pub fn token(&self, subject: &str) -> Result<String, IssuerError> {
        self.token_valid_for(subject, Duration::from_secs(3600))
    }

    pub fn token_valid_for(
        &self,
        subject: &str,
        lifetime: Duration,
    ) -> Result<String, IssuerError> {
        self.token_for(subject, CONTROL_AUDIENCE, lifetime)
    }

    /// A token of `subject` for `audience`, such as the assertion a federated client presents.
    pub fn token_for(
        &self,
        subject: &str,
        audience: &str,
        lifetime: Duration,
    ) -> Result<String, IssuerError> {
        self.token_for_issued_at(subject, audience, now_seconds()?, lifetime)
    }

    /// A control token of `subject` issued at `issued_at` (seconds since the epoch): a scenario on a manual clock
    /// issues at the time its nodes read, never at the host's, which the clock trails by the real time since the
    /// cluster was made.
    pub fn token_issued_at(
        &self,
        subject: &str,
        issued_at: u64,
        lifetime: Duration,
    ) -> Result<String, IssuerError> {
        self.token_for_issued_at(subject, CONTROL_AUDIENCE, issued_at, lifetime)
    }

    fn token_for_issued_at(
        &self,
        subject: &str,
        audience: &str,
        issued_at: u64,
        lifetime: Duration,
    ) -> Result<String, IssuerError> {
        self.mint(&json!({
            "iss": self.issuer(),
            "aud": audience,
            "sub": subject,
            "iat": issued_at,
            "exp": issued_at + lifetime.as_secs(),
        }))
    }

    /// A token carrying exactly `claims`, signed with this issuer's key: a scenario that needs an `iss` another
    /// issuer has, an expiry in the past or a claim of its own makes the claims itself.
    pub fn mint(&self, claims: &Value) -> Result<String, IssuerError> {
        let header = json!({"alg": "ES256", "typ": "JWT", "kid": KEY_ID});
        let signing_input = format!(
            "{}.{}",
            BASE64URL.encode(header.to_string()),
            BASE64URL.encode(claims.to_string())
        );
        let signature = self
            .key
            .sign(&SystemRandom::new(), signing_input.as_bytes())
            .map_err(|error| IssuerError::Key(error.to_string()))?;
        Ok(format!(
            "{signing_input}.{}",
            BASE64URL.encode(signature.as_ref())
        ))
    }
}

/// The seconds since the Unix epoch on the host's clock, which the nodes of a scenario on real time read.
pub fn now_seconds() -> Result<u64, IssuerError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs())
        .map_err(|error| IssuerError::Key(error.to_string()))
}

impl Drop for Issuer {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

fn key_set(public_key: &[u8], also: Vec<Value>) -> Result<Value, IssuerError> {
    match public_key {
        [UNCOMPRESSED_POINT, coordinates @ ..] if coordinates.len() == 2 * COORDINATE_BYTES => {
            let (x, y) = coordinates.split_at(COORDINATE_BYTES);
            let mut keys = vec![json!({
                "kty": "EC", "crv": "P-256", "alg": "ES256", "use": "sig", "kid": KEY_ID,
                "x": BASE64URL.encode(x), "y": BASE64URL.encode(y),
            })];
            keys.extend(also);
            Ok(json!({ "keys": keys }))
        }
        _other => Err(IssuerError::Key(
            "the public key is not an uncompressed P-256 point".to_owned(),
        )),
    }
}

#[expect(
    clippy::print_stderr,
    reason = "a task that serves the key set has nowhere else to say it failed"
)]
fn tracing_free_report(failed: &std::io::Error) {
    eprintln!("the issuer's key set server failed: {failed}");
}

#[cfg(test)]
#[path = "issuer_test.rs"]
mod issuer_test;
