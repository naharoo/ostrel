use std::error::Error;
use std::fmt;
use std::io;
use std::sync::Arc;

use ostrel_config::{BackendClientCertConfig, BackendTlsConfig, SecretRef, SecretSource};
use redis::{
    Client, ClientTlsConfig, ConnectionAddr, ConnectionInfo, RedisError, TlsCertificates, TlsMode,
};
use rustls::client::WantsClientCert;
use rustls::pki_types::pem::{self, PemObject};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ClientConfig, ConfigBuilder, RootCertStore};

use crate::error::ConnectError;
use crate::settings::SettingsError;

/// TLS to Redis: the certificates the adapter trusts and presents, read and checked once.
#[derive(Debug, Clone)]
pub struct RedisTls {
    certificates: TlsCertificates,
    server_check: ServerCheck,
}

/// Whether a node verifies the certificate Redis presents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerCheck {
    Verify,
    Skip,
}

/// How a node's connections to Redis travel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Plaintext,
    Tls(ServerCheck),
}

/// Why Redis's certificate is not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CertificateProblem {
    UnknownIssuer,
    Expired,
    WrongHostname,
    Invalid,
}

/// A PEM file that does not parse. Two are equal when they report the same problem.
#[derive(Debug)]
pub struct InvalidPem(pub(crate) pem::Error);

impl RedisTls {
    /// TLS that verifies Redis against the system's root certificates and presents no client certificate.
    pub fn system_roots() -> Self {
        Self {
            certificates: TlsCertificates {
                client_tls: None,
                root_cert: None,
            },
            server_check: ServerCheck::Verify,
        }
    }

    /// The `backend.redis.tls` section, or `None` while it is disabled; its files and key are read through
    /// `secrets`, here and nowhere else.
    pub fn from_config(
        config: &BackendTlsConfig,
        secrets: &SecretSource<'_>,
    ) -> Result<Option<Self>, SettingsError> {
        if !config.enabled {
            return if config.ca_file.is_some()
                || config.client_cert.is_some()
                || config.insecure_skip_verify
            {
                Err(SettingsError::TlsSettingsWithoutTls)
            } else {
                Ok(None)
            };
        }
        let (root_cert, server_check) = match (&config.ca_file, config.insecure_skip_verify) {
            (Some(_), true) => return Err(SettingsError::CaFileWithInsecureSkipVerify),
            (Some(ca_file), false) => (
                Some(read_ca_file(&SecretRef::File(ca_file.clone()), secrets)?),
                ServerCheck::Verify,
            ),
            (None, false) => (None, ServerCheck::Verify),
            (None, true) => (None, ServerCheck::Skip),
        };
        let client_tls = config
            .client_cert
            .as_ref()
            .map(|client_cert| read_client_cert(client_cert, secrets))
            .transpose()?;
        Ok(Some(Self {
            certificates: TlsCertificates {
                client_tls,
                root_cert,
            },
            server_check,
        }))
    }

    pub(crate) fn transport(&self) -> Transport {
        Transport::Tls(self.server_check)
    }

    pub(crate) fn certificates(&self) -> TlsCertificates {
        self.certificates.clone()
    }

    pub(crate) fn mode(&self) -> TlsMode {
        match self.server_check {
            ServerCheck::Verify => TlsMode::Secure,
            ServerCheck::Skip => TlsMode::Insecure,
        }
    }

    /// `info`, reached over this TLS instead of the transport its URL names.
    pub(crate) fn secure(&self, info: ConnectionInfo) -> Result<ConnectionInfo, SettingsError> {
        let (ConnectionAddr::Tcp(host, port) | ConnectionAddr::TcpTls { host, port, .. }) =
            info.addr()
        else {
            return Err(SettingsError::TlsOverUnixSocket);
        };
        let addr = ConnectionAddr::TcpTls {
            host: host.clone(),
            port: *port,
            insecure: self.server_check == ServerCheck::Skip,
            tls_params: None,
        };
        Ok(self.with_certificates(info.set_addr(addr)))
    }

    #[expect(
        clippy::expect_used,
        reason = "redis-rs parses the certificates and key again, which from_config already parsed and checked"
    )]
    fn with_certificates(&self, info: ConnectionInfo) -> ConnectionInfo {
        Client::build_with_tls(info, self.certificates())
            .expect("the certificates and key were checked when RedisTls was built")
            .get_connection_info()
            .clone()
    }
}

impl Transport {
    /// What a node logs at startup about connecting this way, if anything.
    pub fn warning(self) -> Option<&'static str> {
        match self {
            Self::Plaintext => {
                Some("Redis connections are not encrypted; enable backend.redis.tls")
            }
            Self::Tls(ServerCheck::Skip) => Some(
                "Redis connections do not verify the server certificate; unset backend.redis.tls.insecure_skip_verify",
            ),
            Self::Tls(ServerCheck::Verify) => None,
        }
    }
}

fn read_ca_file(ca_file: &SecretRef, secrets: &SecretSource<'_>) -> Result<Vec<u8>, SettingsError> {
    let pem = ca_file.resolve(secrets).map_err(SettingsError::CaFile)?;
    let authorities = certificates(pem.expose()).map_err(SettingsError::CaFileInvalid)?;
    if authorities.is_empty() {
        return Err(SettingsError::CaFileWithoutCertificates);
    }
    let mut trust_anchors = RootCertStore::empty();
    for authority in authorities {
        trust_anchors
            .add(authority)
            .map_err(SettingsError::CaFileUntrustworthy)?;
    }
    Ok(pem.expose().to_vec())
}

fn read_client_cert(
    client_cert: &BackendClientCertConfig,
    secrets: &SecretSource<'_>,
) -> Result<ClientTlsConfig, SettingsError> {
    let cert_pem = SecretRef::File(client_cert.cert_file.clone())
        .resolve(secrets)
        .map_err(SettingsError::ClientCertFile)?;
    let chain = match certificates(cert_pem.expose()) {
        Ok(chain) if chain.is_empty() => return Err(SettingsError::ClientCertWithoutCertificates),
        Ok(chain) => chain,
        Err(invalid) => return Err(SettingsError::ClientCertInvalid(invalid)),
    };
    let key_pem = client_cert
        .key
        .resolve(secrets)
        .map_err(SettingsError::ClientKey)?;
    let key = PrivateKeyDer::from_pem_slice(key_pem.expose())
        .map_err(|_unquotable| SettingsError::ClientKeyInvalid)?;
    client_auth_builder()
        .with_client_auth_cert(chain, key)
        .map_err(SettingsError::ClientKeyMismatch)?;
    Ok(ClientTlsConfig {
        client_cert: cert_pem.expose().to_vec(),
        client_key: key_pem.expose().to_vec(),
    })
}

fn certificates(pem: &[u8]) -> Result<Vec<CertificateDer<'static>>, InvalidPem> {
    CertificateDer::pem_slice_iter(pem)
        .collect::<Result<_, _>>()
        .map_err(InvalidPem)
}

/// A client configuration up to its certificate, only to have rustls check that a key belongs to its
/// certificate before any connection needs them.
#[expect(
    clippy::expect_used,
    reason = "the ring provider supports every default protocol version"
)]
fn client_auth_builder() -> ConfigBuilder<ClientConfig, WantsClientCert> {
    ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("the ring provider supports the default protocol versions")
        .with_root_certificates(RootCertStore::empty())
}

/// Classifies a failed connect: a certificate rustls rejected, another TLS failure, or a Redis that cannot be
/// reached at all.
pub(crate) fn connect_error(error: RedisError) -> ConnectError {
    match tls_failure(&error).map(problem_of) {
        Some(Some(problem)) => ConnectError::ServerCertificateRejected {
            problem,
            source: error,
        },
        Some(None) => ConnectError::TlsHandshakeFailed { source: error },
        None => ConnectError::Unreachable { source: error },
    }
}

/// redis-rs keeps the I/O error behind an `Arc`, and `io::Error` hides the rustls error from `source()`, so
/// it is found by downcasting each layer.
fn tls_failure(error: &RedisError) -> Option<&rustls::Error> {
    error
        .source()?
        .downcast_ref::<Arc<dyn Error + Send + Sync>>()?
        .downcast_ref::<io::Error>()?
        .get_ref()?
        .downcast_ref::<rustls::Error>()
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "rustls adds certificate errors in minor releases; those not named here make a certificate invalid"
)]
fn problem_of(failure: &rustls::Error) -> Option<CertificateProblem> {
    let rustls::Error::InvalidCertificate(certificate) = failure else {
        return None;
    };
    Some(match certificate {
        rustls::CertificateError::UnknownIssuer => CertificateProblem::UnknownIssuer,
        rustls::CertificateError::Expired | rustls::CertificateError::ExpiredContext { .. } => {
            CertificateProblem::Expired
        }
        rustls::CertificateError::NotValidForName
        | rustls::CertificateError::NotValidForNameContext { .. } => {
            CertificateProblem::WrongHostname
        }
        _ => CertificateProblem::Invalid,
    })
}

impl fmt::Display for CertificateProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnknownIssuer => "no trusted certificate authority signed it",
            Self::Expired => "it has expired",
            Self::WrongHostname => "it does not name the host the node connected to",
            Self::Invalid => "it is invalid",
        })
    }
}

impl fmt::Display for InvalidPem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl Error for InvalidPem {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.0)
    }
}

impl PartialEq for InvalidPem {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_string() == other.0.to_string()
    }
}

#[cfg(test)]
#[path = "tls_test.rs"]
mod tls_test;
