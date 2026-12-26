use std::error::Error;
use std::fmt;
use std::sync::Arc;

use ostrel_config::{BackendClientCertConfig, BackendTlsConfig, SecretRef, SecretSource};
use rustls::client::WantsClientCert;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::pem::{self, PemObject};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{ClientConfig, ConfigBuilder, DigitallySignedStruct, RootCertStore, SignatureScheme};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::settings::SettingsError;

/// TLS to Postgres: the certificates the adapter trusts and presents, read and checked once.
#[derive(Clone)]
pub struct PostgresTls {
    pub(crate) trust: Trust,
    pub(crate) client: Option<ClientIdentity>,
    pub(crate) server_check: ServerCheck,
    config: Arc<ClientConfig>,
}

/// The authorities a server's certificate is checked against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Trust {
    SystemRoots,
    /// The PEM of `backend.postgres.tls.ca_file`, which replaces the system roots.
    CaFile(Vec<u8>),
}

/// The certificate chain a node presents and its private key, both PEM.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ClientIdentity {
    pub(crate) client_cert: Vec<u8>,
    pub(crate) client_key: Vec<u8>,
}

/// Whether a node verifies the certificate Postgres presents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerCheck {
    Verify,
    Skip,
}

/// How a node's connections to Postgres travel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Plaintext,
    Tls(ServerCheck),
}

/// Why Postgres's certificate is not accepted.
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

impl PostgresTls {
    /// TLS that verifies Postgres against the system's root certificates and presents no client certificate.
    pub fn system_roots() -> Self {
        let mut roots = RootCertStore::empty();
        let system = rustls_native_certs::load_native_certs();
        if !system.errors.is_empty() {
            tracing::debug!(errors = ?system.errors, "some system root certificates could not be loaded");
        }
        roots.add_parsable_certificates(system.certs);
        Self {
            trust: Trust::SystemRoots,
            client: None,
            server_check: ServerCheck::Verify,
            config: Arc::new(
                client_config_builder()
                    .with_root_certificates(roots)
                    .with_no_client_auth(),
            ),
        }
    }

    /// The `backend.postgres.tls` section, or `None` while it is disabled; its files and key are read through
    /// `secrets`, here and nowhere else.
    ///
    /// # Errors
    ///
    /// When a setting is given without TLS enabled, or a file or key cannot be read or is not what it must be.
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
        let (trust, server_check) = match (&config.ca_file, config.insecure_skip_verify) {
            (Some(_), true) => return Err(SettingsError::CaFileWithInsecureSkipVerify),
            (Some(ca_file), false) => (
                Trust::CaFile(read_ca_file(&SecretRef::File(ca_file.clone()), secrets)?),
                ServerCheck::Verify,
            ),
            (None, false) => (Trust::SystemRoots, ServerCheck::Verify),
            (None, true) => (Trust::SystemRoots, ServerCheck::Skip),
        };
        let client = config
            .client_cert
            .as_ref()
            .map(|client_cert| read_client_cert(client_cert, secrets))
            .transpose()?;
        let config = build_config(&trust, server_check, client.as_ref())?;
        Ok(Some(Self {
            trust,
            client,
            server_check,
            config: Arc::new(config),
        }))
    }

    pub fn transport(&self) -> Transport {
        Transport::Tls(self.server_check)
    }

    pub(crate) fn connector(&self) -> MakeRustlsConnect {
        MakeRustlsConnect::new(ClientConfig::clone(&self.config))
    }
}

impl fmt::Debug for PostgresTls {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let client: &dyn fmt::Debug = if self.client.is_some() {
            &"<redacted>"
        } else {
            &"none"
        };
        f.debug_struct("PostgresTls")
            .field("trust", &self.trust)
            .field("client", client)
            .field("server_check", &self.server_check)
            .finish_non_exhaustive()
    }
}

impl Transport {
    /// What a node logs at startup about connecting this way, if anything.
    pub fn warning(self) -> Option<&'static str> {
        match self {
            Self::Plaintext => {
                Some("Postgres connections are not encrypted; enable backend.postgres.tls")
            }
            Self::Tls(ServerCheck::Skip) => Some(
                "Postgres connections do not verify the server certificate; unset backend.postgres.tls.insecure_skip_verify",
            ),
            Self::Tls(ServerCheck::Verify) => None,
        }
    }
}

impl Transport {
    /// What a node logs at startup about connecting this way for `LISTEN`, if anything.
    pub(crate) fn listen_warning(self) -> Option<&'static str> {
        match self {
            Self::Plaintext => Some(
                "Postgres listen connections are not encrypted; add sslmode=require to backend.postgres.notifications.url, or enable backend.postgres.tls",
            ),
            Self::Tls(ServerCheck::Skip) => Some(
                "Postgres listen connections do not verify the server certificate; unset backend.postgres.tls.insecure_skip_verify",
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
) -> Result<ClientIdentity, SettingsError> {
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
    client_config_builder()
        .with_root_certificates(RootCertStore::empty())
        .with_client_auth_cert(chain, key)
        .map_err(SettingsError::ClientKeyMismatch)?;
    Ok(ClientIdentity {
        client_cert: cert_pem.expose().to_vec(),
        client_key: key_pem.expose().to_vec(),
    })
}

fn certificates(pem: &[u8]) -> Result<Vec<CertificateDer<'static>>, InvalidPem> {
    CertificateDer::pem_slice_iter(pem)
        .collect::<Result<_, _>>()
        .map_err(InvalidPem)
}

fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

#[expect(
    clippy::expect_used,
    reason = "the ring provider supports every default protocol version"
)]
fn client_config_builder() -> ConfigBuilder<ClientConfig, rustls::WantsVerifier> {
    ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .expect("the ring provider supports the default protocol versions")
}

/// The client configuration `trust`, `server_check` and `client` describe; the files they came from were
/// checked when they were read.
fn build_config(
    trust: &Trust,
    server_check: ServerCheck,
    client: Option<&ClientIdentity>,
) -> Result<ClientConfig, SettingsError> {
    let builder = client_config_builder();
    let with_server = match (server_check, trust) {
        (ServerCheck::Skip, _) => builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyServerCertificate::new())),
        (ServerCheck::Verify, Trust::CaFile(pem)) => {
            let mut roots = RootCertStore::empty();
            for authority in certificates(pem).map_err(SettingsError::CaFileInvalid)? {
                roots
                    .add(authority)
                    .map_err(SettingsError::CaFileUntrustworthy)?;
            }
            builder.with_root_certificates(roots)
        }
        (ServerCheck::Verify, Trust::SystemRoots) => {
            let mut roots = RootCertStore::empty();
            roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
            builder.with_root_certificates(roots)
        }
    };
    complete(with_server, client)
}

fn complete(
    builder: ConfigBuilder<ClientConfig, WantsClientCert>,
    client: Option<&ClientIdentity>,
) -> Result<ClientConfig, SettingsError> {
    let Some(identity) = client else {
        return Ok(builder.with_no_client_auth());
    };
    let chain = certificates(&identity.client_cert).map_err(SettingsError::ClientCertInvalid)?;
    let key = PrivateKeyDer::from_pem_slice(&identity.client_key)
        .map_err(|_unquotable| SettingsError::ClientKeyInvalid)?;
    builder
        .with_client_auth_cert(chain, key)
        .map_err(SettingsError::ClientKeyMismatch)
}

/// Accepts whatever certificate the server presents: for `insecure_skip_verify` alone.
#[derive(Debug)]
struct AnyServerCertificate {
    algorithms: WebPkiSupportedAlgorithms,
}

impl AnyServerCertificate {
    fn new() -> Self {
        Self {
            algorithms: provider().signature_verification_algorithms,
        }
    }
}

impl ServerCertVerifier for AnyServerCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// The certificate problem a TLS failure names, or `None` for a failure that is not about the certificate.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "rustls adds certificate errors in minor releases; those not named here make a certificate invalid"
)]
pub(crate) fn certificate_problem(failure: &rustls::Error) -> Option<CertificateProblem> {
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
