//! The TLS a data Listener terminates itself, loaded from the files its `tls` names.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ostrel_config::{ListenerConfig, ListenerTls};
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::TlsAcceptor;

/// Why the TLS material of a Listener cannot be used: a start it must abort, since a Listener that serves
/// plaintext where the operator asked for TLS would carry credentials in the clear.
///
/// Every variant names the config key whose file is at fault and that file, and never what the file holds.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TlsUnusable {
    #[error("{key}: cannot read `{}`: {kind}", path.display())]
    Unreadable {
        key: String,
        path: PathBuf,
        kind: io::ErrorKind,
    },
    #[error("{key}: `{}` holds no PEM certificate", path.display())]
    NoCertificate { key: String, path: PathBuf },
    #[error("{key}: `{}` holds no PEM private key", path.display())]
    NoPrivateKey { key: String, path: PathBuf },
    #[error("{key}: the private key does not belong to the certificate")]
    KeyMismatch { key: String },
    /// The TLS library refused the material for a reason this node cannot tell further: `key` is the file at
    /// fault where the library says which, and the section of the Listener otherwise, and `reason` is its words.
    #[error("{key}: {reason}")]
    Rejected { key: String, reason: String },
}

/// Every Listener whose TLS material cannot be used, so that an operator fixes them in one go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsProblems(pub Vec<TlsUnusable>);

impl std::fmt::Display for TlsProblems {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut problems = self.0.iter();
        if let Some(first) = problems.next() {
            write!(f, "{first}")?;
        }
        problems.try_for_each(|problem| write!(f, "\n{problem}"))
    }
}

impl std::error::Error for TlsProblems {}

/// The acceptor of each Listener of the config, in order: none for one that sets no `tls`, and for the rest
/// the acceptor its files make, or every problem of every Listener's files.
pub fn acceptors(listeners: &[ListenerConfig]) -> Result<Vec<Option<TlsAcceptor>>, TlsProblems> {
    let mut problems = Vec::new();
    let mut acceptors = Vec::with_capacity(listeners.len());
    for (index, listener) in listeners.iter().enumerate() {
        match listener
            .tls
            .as_ref()
            .map(|tls| acceptor(&format!("listeners[{index}]"), tls))
        {
            None => acceptors.push(None),
            Some(Ok(acceptor)) => acceptors.push(Some(acceptor)),
            Some(Err(problem)) => problems.push(problem),
        }
    }
    if problems.is_empty() {
        Ok(acceptors)
    } else {
        Err(TlsProblems(problems))
    }
}

/// The acceptor of the Listener at config key `listener` (such as `listeners[2]`), which negotiates HTTP/2 or
/// HTTP/1.1 by ALPN.
pub fn acceptor(listener: &str, tls: &ListenerTls) -> Result<TlsAcceptor, TlsUnusable> {
    let cert_key = format!("{listener}.tls.cert_file");
    let key_key = format!("{listener}.tls.key_file");
    let chain = certificates(&cert_key, &tls.cert_file)?;
    let key = private_key(&key_key, &tls.key_file)?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| TlsUnusable::Rejected {
            key: format!("{listener}.tls"),
            reason: error.to_string(),
        })?;
    let mut config = builder
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(|error| why_rejected(listener, &error))?;
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(config)))
}

/// What can be told of why the TLS library refused a certificate and key: that the key is not the certificate's,
/// that the certificate cannot be parsed, or that the key is of no kind the library loads. Anything else is
/// said in the library's words, at the section, since the file at fault is not known.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "rustls::Error is non-exhaustive, and the causes this node cannot tell apart are reported as the library's words"
)]
fn why_rejected(listener: &str, error: &rustls::Error) -> TlsUnusable {
    let at = |file: &str| format!("{listener}.tls.{file}");
    match error {
        rustls::Error::InconsistentKeys(rustls::InconsistentKeys::KeyMismatch) => {
            TlsUnusable::KeyMismatch {
                key: at("key_file"),
            }
        }
        rustls::Error::InvalidCertificate(_) | rustls::Error::NoCertificatesPresented => {
            TlsUnusable::Rejected {
                key: at("cert_file"),
                reason: error.to_string(),
            }
        }
        rustls::Error::General(_) => TlsUnusable::Rejected {
            key: at("key_file"),
            reason: error.to_string(),
        },
        _ => TlsUnusable::Rejected {
            key: format!("{listener}.tls"),
            reason: error.to_string(),
        },
    }
}

fn certificates(key: &str, path: &Path) -> Result<Vec<CertificateDer<'static>>, TlsUnusable> {
    let pem = read(key, path)?;
    let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(&pem)
        .filter_map(Result::ok)
        .collect();
    if chain.is_empty() {
        return Err(TlsUnusable::NoCertificate {
            key: key.to_owned(),
            path: path.to_owned(),
        });
    }
    Ok(chain)
}

fn private_key(key: &str, path: &Path) -> Result<PrivateKeyDer<'static>, TlsUnusable> {
    let pem = read(key, path)?;
    PrivateKeyDer::from_pem_slice(&pem).map_err(|_missing| TlsUnusable::NoPrivateKey {
        key: key.to_owned(),
        path: path.to_owned(),
    })
}

fn read(key: &str, path: &Path) -> Result<Vec<u8>, TlsUnusable> {
    std::fs::read(path).map_err(|source| TlsUnusable::Unreadable {
        key: key.to_owned(),
        path: path.to_owned(),
        kind: source.kind(),
    })
}

#[cfg(test)]
#[path = "tls_test.rs"]
mod tls_test;
