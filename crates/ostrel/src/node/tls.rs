//! The TLS a data Listener terminates itself, loaded from the files its `tls` names.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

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
pub fn acceptors(listeners: &[ListenerConfig]) -> Result<Vec<Option<Reloadable>>, TlsProblems> {
    let mut problems = Vec::new();
    let mut acceptors = Vec::with_capacity(listeners.len());
    for (index, listener) in listeners.iter().enumerate() {
        match listener
            .tls
            .as_ref()
            .map(|tls| Reloadable::loaded(&format!("listeners[{index}]"), tls))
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

/// The acceptor a port hands each connection it accepts, which the files it was made from can replace.
///
/// A connection takes the acceptor current at its accept and finishes its handshake with it, so a replacement
/// reaches the connections accepted after it and never one in flight. The acceptor sits behind a lock that is
/// held only to clone it, never across a handshake or any other wait.
#[derive(Clone)]
pub struct Reloadable {
    shared: Arc<Swapped>,
}

struct Swapped {
    acceptor: RwLock<TlsAcceptor>,
    /// Absent: the acceptor was not made from files, and nothing replaces it.
    source: Option<Source>,
    /// How many looks at the files have ended.
    looks: AtomicU64,
    /// Whether a look at the files is going on.
    looking: AtomicBool,
}

struct Source {
    key: String,
    files: ListenerTls,
    seen: Mutex<Seen>,
}

/// What the last look at the files found, so that material is neither rebuilt nor complained of twice.
#[derive(Default)]
struct Seen {
    /// The contents of the certificate file and the key file the held acceptor, or the last refusal, was made of.
    contents: Option<(Vec<u8>, Vec<u8>)>,
    /// The last files that could not be read, which is said once however many looks find them so.
    unreadable: Option<TlsUnusable>,
    /// Why the material of `contents` was refused, while the acceptor held is still the one before it.
    refused: Option<TlsUnusable>,
}

/// Clears the flag of a look that is going on when it is dropped, however the look ended.
struct GoingOn<'a>(&'a AtomicBool);

impl Drop for GoingOn<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// What a look at the files of a [`Reloadable`] came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reload {
    /// The files hold what they held at the last look, or the acceptor has no files.
    Unchanged,
    /// The files hold new material, which every connection accepted from now on is served with.
    Replaced,
    /// The new material cannot be used, and the acceptor it replaces stays in use.
    Kept(TlsUnusable),
}

impl From<TlsAcceptor> for Reloadable {
    fn from(acceptor: TlsAcceptor) -> Self {
        Self {
            shared: Arc::new(Swapped {
                acceptor: RwLock::new(acceptor),
                source: None,
                looks: AtomicU64::new(0),
                looking: AtomicBool::new(false),
            }),
        }
    }
}

impl Reloadable {
    /// The acceptor of the Listener at config key `listener`, made of the files its `tls` names, which
    /// [`Reloadable::reload`] looks at again.
    pub fn loaded(listener: &str, tls: &ListenerTls) -> Result<Self, TlsUnusable> {
        let contents = contents_of(listener, tls).ok();
        let acceptor = acceptor(listener, tls)?;
        Ok(Self {
            shared: Arc::new(Swapped {
                acceptor: RwLock::new(acceptor),
                source: Some(Source {
                    key: listener.to_owned(),
                    files: tls.clone(),
                    seen: Mutex::new(Seen {
                        contents,
                        unreadable: None,
                        refused: None,
                    }),
                }),
                looks: AtomicU64::new(0),
                looking: AtomicBool::new(false),
            }),
        })
    }

    /// The acceptor for the connection that is accepted now.
    pub fn acceptor(&self) -> TlsAcceptor {
        self.shared
            .acceptor
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether the files this was made from are looked at again.
    pub fn reloads(&self) -> bool {
        self.shared.source.is_some()
    }

    /// Looks at the files again. New material that loads replaces the acceptor; material that does not leaves
    /// the acceptor as it is and is said in the log once, so that a listener never drops to plaintext or to
    /// nothing for a renewal that went wrong.
    pub fn reload(&self) -> Reload {
        let looked = self.look();
        let _before = self.shared.looks.fetch_add(1, Ordering::AcqRel);
        looked
    }

    /// As [`Reloadable::reload`], unless a look is going on already: that one is not looked over, and none is begun
    /// behind a read that does not end.
    pub fn reload_unless_going_on(&self) -> Option<Reload> {
        self.unless_going_on(|| self.look())
    }

    fn unless_going_on(&self, look: impl FnOnce() -> Reload) -> Option<Reload> {
        if self.shared.looking.swap(true, Ordering::AcqRel) {
            return None;
        }
        let _going_on = GoingOn(&self.shared.looking);
        let looked = look();
        drop(_going_on);
        let _before = self.shared.looks.fetch_add(1, Ordering::AcqRel);
        Some(looked)
    }

    /// How many looks at the files have ended, whatever each came to.
    pub fn looks(&self) -> u64 {
        self.shared.looks.load(Ordering::Acquire)
    }

    fn look(&self) -> Reload {
        let Some(source) = &self.shared.source else {
            return Reload::Unchanged;
        };
        let mut seen = source.seen.lock().unwrap_or_else(PoisonError::into_inner);
        let contents = match contents_of(&source.key, &source.files) {
            Ok(contents) => contents,
            Err(problem) => {
                if seen.unreadable.as_ref() != Some(&problem) {
                    Self::say_kept(source, &problem);
                    seen.unreadable = Some(problem.clone());
                }
                return Reload::Kept(problem);
            }
        };
        let was_unreadable = seen.unreadable.take().is_some();
        if seen.contents.as_ref() == Some(&contents) {
            return match seen.refused.clone() {
                Some(problem) if was_unreadable => {
                    Self::say_kept(source, &problem);
                    Reload::Kept(problem)
                }
                _ => Reload::Unchanged,
            };
        }
        seen.contents = Some(contents);
        seen.refused = None;
        match acceptor(&source.key, &source.files) {
            Ok(replacement) => {
                *self
                    .shared
                    .acceptor
                    .write()
                    .unwrap_or_else(PoisonError::into_inner) = replacement;
                tracing::info!(listener = %source.key, "the TLS material of a listener was reloaded");
                Reload::Replaced
            }
            Err(problem) => {
                Self::say_kept(source, &problem);
                seen.refused = Some(problem.clone());
                Reload::Kept(problem)
            }
        }
    }

    fn say_kept(source: &Source, problem: &TlsUnusable) {
        tracing::warn!(
            listener = %source.key,
            %problem,
            "the TLS material of a listener could not be reloaded; the material it serves stays in use"
        );
    }
}

fn contents_of(listener: &str, tls: &ListenerTls) -> Result<(Vec<u8>, Vec<u8>), TlsUnusable> {
    Ok((
        read(&format!("{listener}.tls.cert_file"), &tls.cert_file)?,
        read(&format!("{listener}.tls.key_file"), &tls.key_file)?,
    ))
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
