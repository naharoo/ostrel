use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ostrel_config::FederationEntry;
use rustls::RootCertStore;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use serde_json::Value;

use super::jwks_cache::FetchKeySet;
use crate::jwt::{JwkError, KeySet};

/// Where an issuer's keys are fetched from. Only URLs from the config are ever fetched, never URLs from tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JwksSource {
    pub issuer: String,
    /// Unset means OIDC discovery under `issuer`.
    pub jwks_uri: Option<String>,
    /// When set, the only CA trusted for these endpoints.
    pub ca_certificate_pem: Option<Vec<u8>>,
    /// Read again before every fetch, because projected tokens rotate.
    pub bearer_token_file: Option<PathBuf>,
}

/// Fetches an issuer's JWKS over HTTP(S), without following redirects.
pub struct HttpJwksFetcher {
    client: reqwest::Client,
    issuer: String,
    jwks_uri: Option<String>,
    bearer_token_file: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JwksFetcherBuildError {
    #[error("the CA certificate holds no PEM certificate")]
    InvalidCaCertificate,
    #[error("cannot read the CA certificate `{}`: {kind}", path.display())]
    CaCertificateUnreadable { path: PathBuf, kind: io::ErrorKind },
    #[error("cannot set up the HTTP client for key-set fetches: {message}")]
    ClientSetup { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JwksFetchError {
    #[error("cannot connect to `{url}`")]
    Unreachable { url: String },
    #[error("`{url}` did not answer in time")]
    TimedOut { url: String },
    #[error("the request to `{url}` failed")]
    Request { url: String },
    #[error("`{url}` answered {status}")]
    Status { url: String, status: u16 },
    #[error("`{url}` did not serve a usable key set: {source}")]
    InvalidDocument { url: String, source: JwkError },
    #[error("the discovery document at `{url}` has no `jwks_uri`")]
    InvalidDiscoveryDocument { url: String },
    #[error("cannot read the bearer token `{}`: {kind}", path.display())]
    BearerTokenUnreadable { path: PathBuf, kind: io::ErrorKind },
}

const DISCOVERY_PATH: &str = "/.well-known/openid-configuration";

impl HttpJwksFetcher {
    pub fn new(source: JwksSource, fetch_timeout: Duration) -> Result<Self, JwksFetcherBuildError> {
        let mut builder = reqwest::Client::builder()
            .use_rustls_tls()
            .timeout(fetch_timeout)
            .redirect(reqwest::redirect::Policy::none());
        if let Some(pem) = &source.ca_certificate_pem {
            builder = builder.tls_built_in_root_certs(false);
            for certificate in ca_certificates(pem)? {
                builder = builder.add_root_certificate(
                    reqwest::Certificate::from_der(&certificate)
                        .map_err(|_invalid| JwksFetcherBuildError::InvalidCaCertificate)?,
                );
            }
        }
        let client = builder
            .build()
            .map_err(|error| JwksFetcherBuildError::ClientSetup {
                message: error.to_string(),
            })?;
        Ok(Self {
            client,
            issuer: source.issuer,
            jwks_uri: source.jwks_uri,
            bearer_token_file: source.bearer_token_file,
        })
    }

    /// Builds the fetcher of a federation entry, reading its `jwks_ca_file`.
    pub fn for_federation_entry(
        entry: &FederationEntry,
        fetch_timeout: Duration,
    ) -> Result<Self, JwksFetcherBuildError> {
        let ca_certificate_pem = entry
            .jwks_ca_file
            .as_ref()
            .map(|path| {
                std::fs::read(path).map_err(|error| {
                    JwksFetcherBuildError::CaCertificateUnreadable {
                        path: path.clone(),
                        kind: error.kind(),
                    }
                })
            })
            .transpose()?;
        Self::new(
            JwksSource {
                issuer: entry.issuer.clone(),
                jwks_uri: entry.jwks_uri.clone(),
                ca_certificate_pem,
                bearer_token_file: entry.jwks_bearer_token_file.clone(),
            },
            fetch_timeout,
        )
    }

    pub async fn fetch(&self) -> Result<KeySet, JwksFetchError> {
        let url = match &self.jwks_uri {
            Some(jwks_uri) => jwks_uri.clone(),
            None => self.discover_jwks_uri().await?,
        };
        let body = self.get(&url).await?;
        KeySet::from_jwks_document(&body)
            .map_err(|source| JwksFetchError::InvalidDocument { url, source })
    }

    /// The fetch function a key-set cache calls.
    pub fn into_fetch_key_set(self) -> FetchKeySet {
        let fetcher = Arc::new(self);
        Arc::new(move || {
            let fetcher = Arc::clone(&fetcher);
            Box::pin(async move { fetcher.fetch().await })
        })
    }

    async fn discover_jwks_uri(&self) -> Result<String, JwksFetchError> {
        let url = format!("{}{DISCOVERY_PATH}", self.issuer.trim_end_matches('/'));
        let body = self.get(&url).await?;
        serde_json::from_slice::<Value>(&body)
            .ok()
            .and_then(|document| document.get("jwks_uri")?.as_str().map(str::to_owned))
            .ok_or(JwksFetchError::InvalidDiscoveryDocument { url })
    }

    async fn get(&self, url: &str) -> Result<Vec<u8>, JwksFetchError> {
        let mut request = self.client.get(url);
        if let Some(path) = &self.bearer_token_file {
            let token = tokio::fs::read_to_string(path).await.map_err(|error| {
                JwksFetchError::BearerTokenUnreadable {
                    path: path.clone(),
                    kind: error.kind(),
                }
            })?;
            request = request.bearer_auth(token.trim());
        }
        let response = request
            .send()
            .await
            .map_err(|error| request_failure(url, &error))?;
        let status = response.status();
        if !status.is_success() {
            return Err(JwksFetchError::Status {
                url: url.to_owned(),
                status: status.as_u16(),
            });
        }
        let body = response
            .bytes()
            .await
            .map_err(|error| request_failure(url, &error))?;
        Ok(body.to_vec())
    }
}

fn request_failure(url: &str, error: &reqwest::Error) -> JwksFetchError {
    let url = url.to_owned();
    if error.is_timeout() {
        JwksFetchError::TimedOut { url }
    } else if error.is_connect() {
        JwksFetchError::Unreachable { url }
    } else {
        JwksFetchError::Request { url }
    }
}

/// The DER certificates of a PEM bundle, each checked to be a usable trust anchor.
fn ca_certificates(pem: &[u8]) -> Result<Vec<Vec<u8>>, JwksFetcherBuildError> {
    let mut anchors = RootCertStore::empty();
    let mut certificates = Vec::new();
    for certificate in CertificateDer::pem_slice_iter(pem) {
        let certificate =
            certificate.map_err(|_invalid| JwksFetcherBuildError::InvalidCaCertificate)?;
        certificates.push(certificate.to_vec());
        anchors
            .add(certificate)
            .map_err(|_invalid| JwksFetcherBuildError::InvalidCaCertificate)?;
    }
    if certificates.is_empty() {
        return Err(JwksFetcherBuildError::InvalidCaCertificate);
    }
    Ok(certificates)
}

impl fmt::Debug for HttpJwksFetcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpJwksFetcher")
            .field("issuer", &self.issuer)
            .field("jwks_uri", &self.jwks_uri)
            .field("bearer_token_file", &self.bearer_token_file)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
#[path = "jwks_fetcher_test.rs"]
mod jwks_fetcher_test;
