use std::io;
use std::path::PathBuf;

use ostrel_config::{BackendClientCertConfig, SecretRef, SecretResolutionError};
use rustls::pki_types::{UnixTime, pem};
use rustls::{CertificateError, InconsistentKeys};
use std::time::Duration;

use super::*;
use crate::test_support::{FakeSecrets, TestPki};

const CA_FILE: &str = "/etc/ostrel/postgres-ca.pem";
const CERT_FILE: &str = "/etc/ostrel/postgres-client.pem";
const KEY_FILE: &str = "/run/secrets/postgres-client.key";

fn enabled() -> BackendTlsConfig {
    BackendTlsConfig {
        enabled: true,
        ..BackendTlsConfig::default()
    }
}

fn with_ca_file() -> BackendTlsConfig {
    BackendTlsConfig {
        ca_file: Some(PathBuf::from(CA_FILE)),
        ..enabled()
    }
}

fn with_client_cert() -> BackendTlsConfig {
    BackendTlsConfig {
        client_cert: Some(BackendClientCertConfig {
            cert_file: PathBuf::from(CERT_FILE),
            key: SecretRef::File(PathBuf::from(KEY_FILE)),
        }),
        ..enabled()
    }
}

fn from_config(
    config: &BackendTlsConfig,
    secrets: &FakeSecrets,
) -> Result<Option<PostgresTls>, SettingsError> {
    secrets.as_source(|source| PostgresTls::from_config(config, source))
}

fn tls(config: &BackendTlsConfig, secrets: &FakeSecrets) -> PostgresTls {
    from_config(config, secrets)
        .unwrap()
        .expect("TLS is enabled")
}

fn client_cert_files(pki: &TestPki) -> FakeSecrets {
    let client = pki.issue(&["ostrel-node"]);
    FakeSecrets::default()
        .with_file(CERT_FILE, client.cert_pem)
        .with_file(KEY_FILE, client.key_pem)
}

#[test]
fn disabled_tls_is_no_tls() {
    let tls = from_config(&BackendTlsConfig::default(), &FakeSecrets::default()).unwrap();

    assert!(tls.is_none(), "{tls:?}");
}

#[test]
fn disabled_tls_refuses_every_tls_setting() {
    let disabled = BackendTlsConfig {
        enabled: false,
        ..BackendTlsConfig::default()
    };
    let settings = [
        BackendTlsConfig {
            enabled: false,
            ..with_ca_file()
        },
        BackendTlsConfig {
            enabled: false,
            ..with_client_cert()
        },
        BackendTlsConfig {
            insecure_skip_verify: true,
            ..disabled
        },
    ];

    for config in settings {
        let error = from_config(&config, &FakeSecrets::default()).unwrap_err();

        assert_eq!(error, SettingsError::TlsSettingsWithoutTls, "{config:?}");
    }
}

#[test]
fn enabled_tls_verifies_the_server_against_the_system_roots() {
    let tls = tls(&enabled(), &FakeSecrets::default());

    assert_eq!(tls.server_check, ServerCheck::Verify);
    assert_eq!(tls.trust, Trust::SystemRoots);
    assert!(tls.client.is_none());
}

#[test]
fn system_roots_verify_the_server_and_present_no_client_certificate() {
    let tls = PostgresTls::system_roots();

    assert_eq!(tls.server_check, ServerCheck::Verify);
    assert_eq!(tls.trust, Trust::SystemRoots);
    assert!(tls.client.is_none());
}

#[test]
fn a_ca_file_replaces_the_system_roots() {
    let pki = TestPki::new();
    let secrets = FakeSecrets::default().with_file(CA_FILE, pki.ca_pem());

    let tls = tls(&with_ca_file(), &secrets);

    assert_eq!(tls.server_check, ServerCheck::Verify);
    assert_eq!(tls.trust, Trust::CaFile(pki.ca_pem().into_bytes()));
}

#[test]
fn an_unreadable_ca_file_is_reported() {
    let error = from_config(&with_ca_file(), &FakeSecrets::default()).unwrap_err();

    assert_eq!(
        error,
        SettingsError::CaFile(SecretResolutionError::FileUnreadable {
            path: PathBuf::from(CA_FILE),
            source: io::Error::from(io::ErrorKind::NotFound),
        })
    );
}

#[test]
fn an_empty_ca_file_is_reported() {
    let secrets = FakeSecrets::default().with_file(CA_FILE, "");

    let error = from_config(&with_ca_file(), &secrets).unwrap_err();

    assert_eq!(
        error,
        SettingsError::CaFile(SecretResolutionError::FileEmpty {
            path: PathBuf::from(CA_FILE)
        })
    );
}

#[test]
fn a_ca_file_without_a_certificate_is_rejected() {
    let secrets = FakeSecrets::default().with_file(CA_FILE, "not a certificate\n");

    let error = from_config(&with_ca_file(), &secrets).unwrap_err();

    assert_eq!(error, SettingsError::CaFileWithoutCertificates);
}

#[test]
fn a_ca_file_with_broken_pem_is_rejected() {
    let secrets = FakeSecrets::default().with_file(CA_FILE, "-----BEGIN CERTIFICATE-----\nAAAA\n");

    let error = from_config(&with_ca_file(), &secrets).unwrap_err();

    assert_eq!(
        error,
        SettingsError::CaFileInvalid(InvalidPem(pem::Error::MissingSectionEnd {
            end_marker: b"CERTIFICATE".to_vec()
        }))
    );
}

#[test]
fn a_ca_file_with_a_certificate_that_cannot_be_a_trust_anchor_is_rejected() {
    let secrets = FakeSecrets::default().with_file(
        CA_FILE,
        "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
    );

    let error = from_config(&with_ca_file(), &secrets).unwrap_err();

    assert_eq!(
        error,
        SettingsError::CaFileUntrustworthy(rustls::Error::InvalidCertificate(
            CertificateError::BadEncoding
        ))
    );
}

#[test]
fn a_pem_failure_reports_the_parser_error_as_its_source() {
    let secrets = FakeSecrets::default().with_file(CA_FILE, "-----BEGIN CERTIFICATE-----\nAAAA\n");

    let error = from_config(&with_ca_file(), &secrets).unwrap_err();

    let invalid = error.source().expect("the invalid PEM");
    assert_eq!(
        invalid.to_string(),
        "missing section end marker: [67, 69, 82, 84, 73, 70, 73, 67, 65, 84, 69]"
    );
    assert_eq!(
        invalid.source().map(ToString::to_string),
        Some(invalid.to_string())
    );
}

#[test]
fn insecure_skip_verify_skips_the_server_check() {
    let config = BackendTlsConfig {
        insecure_skip_verify: true,
        ..enabled()
    };

    let tls = tls(&config, &FakeSecrets::default());

    assert_eq!(tls.server_check, ServerCheck::Skip);
}

#[test]
fn a_ca_file_is_refused_when_the_server_check_is_skipped() {
    let config = BackendTlsConfig {
        insecure_skip_verify: true,
        ..with_ca_file()
    };

    let error = from_config(&config, &FakeSecrets::default()).unwrap_err();

    assert_eq!(error, SettingsError::CaFileWithInsecureSkipVerify);
}

#[test]
fn a_client_cert_is_presented_with_its_key() {
    let pki = TestPki::new();
    let client = pki.issue(&["ostrel-node"]);
    let secrets = FakeSecrets::default()
        .with_file(CERT_FILE, client.cert_pem.clone())
        .with_file(KEY_FILE, client.key_pem.clone());

    let tls = tls(&with_client_cert(), &secrets);

    let presented = tls.client.expect("a client certificate");
    assert_eq!(presented.client_cert, client.cert_pem.into_bytes());
    assert_eq!(presented.client_key, client.key_pem.into_bytes());
}

#[test]
fn the_client_key_is_read_from_an_environment_variable() {
    let pki = TestPki::new();
    let client = pki.issue(&["ostrel-node"]);
    let config = BackendTlsConfig {
        client_cert: Some(BackendClientCertConfig {
            cert_file: PathBuf::from(CERT_FILE),
            key: SecretRef::Env("OSTREL_POSTGRES_CLIENT_KEY".to_owned()),
        }),
        ..enabled()
    };
    let secrets = FakeSecrets::default()
        .with_file(CERT_FILE, client.cert_pem)
        .with_env("OSTREL_POSTGRES_CLIENT_KEY", &client.key_pem);

    let tls = tls(&config, &secrets);

    let presented = tls.client.expect("a client certificate");
    assert_eq!(presented.client_key, client.key_pem.into_bytes());
}

#[test]
fn the_client_key_is_read_once() {
    let secrets = client_cert_files(&TestPki::new());

    tls(&with_client_cert(), &secrets);

    assert_eq!(secrets.reads_of(KEY_FILE), 1);
    assert_eq!(secrets.reads_of(CERT_FILE), 1);
}

#[test]
fn an_unreadable_client_cert_file_is_reported() {
    let error = from_config(&with_client_cert(), &FakeSecrets::default()).unwrap_err();

    assert_eq!(
        error,
        SettingsError::ClientCertFile(SecretResolutionError::FileUnreadable {
            path: PathBuf::from(CERT_FILE),
            source: io::Error::from(io::ErrorKind::NotFound),
        })
    );
}

#[test]
fn a_client_cert_file_without_a_certificate_is_rejected() {
    let client = TestPki::new().issue(&["ostrel-node"]);
    let secrets = FakeSecrets::default()
        .with_file(CERT_FILE, client.key_pem.clone())
        .with_file(KEY_FILE, client.key_pem);

    let error = from_config(&with_client_cert(), &secrets).unwrap_err();

    assert_eq!(error, SettingsError::ClientCertWithoutCertificates);
}

#[test]
fn a_client_cert_file_with_broken_pem_is_rejected() {
    let client = TestPki::new().issue(&["ostrel-node"]);
    let secrets = FakeSecrets::default()
        .with_file(CERT_FILE, "-----BEGIN CERTIFICATE-----\nAAAA\n")
        .with_file(KEY_FILE, client.key_pem);

    let error = from_config(&with_client_cert(), &secrets).unwrap_err();

    assert_eq!(
        error,
        SettingsError::ClientCertInvalid(InvalidPem(pem::Error::MissingSectionEnd {
            end_marker: b"CERTIFICATE".to_vec()
        }))
    );
}

#[test]
fn an_unresolvable_client_key_is_reported() {
    let client = TestPki::new().issue(&["ostrel-node"]);
    let secrets = FakeSecrets::default().with_file(CERT_FILE, client.cert_pem);

    let error = from_config(&with_client_cert(), &secrets).unwrap_err();

    assert_eq!(
        error,
        SettingsError::ClientKey(SecretResolutionError::FileUnreadable {
            path: PathBuf::from(KEY_FILE),
            source: io::Error::from(io::ErrorKind::NotFound),
        })
    );
}

#[test]
fn a_client_key_that_is_not_a_private_key_is_rejected() {
    let client = TestPki::new().issue(&["ostrel-node"]);
    let secrets = FakeSecrets::default()
        .with_file(CERT_FILE, client.cert_pem.clone())
        .with_file(KEY_FILE, client.cert_pem);

    let error = from_config(&with_client_cert(), &secrets).unwrap_err();

    assert_eq!(error, SettingsError::ClientKeyInvalid);
}

#[test]
fn a_client_key_of_another_certificate_is_rejected() {
    let pki = TestPki::new();
    let client = pki.issue(&["ostrel-node"]);
    let other = pki.issue(&["ostrel-node"]);
    let secrets = FakeSecrets::default()
        .with_file(CERT_FILE, client.cert_pem)
        .with_file(KEY_FILE, other.key_pem);

    let error = from_config(&with_client_cert(), &secrets).unwrap_err();

    assert_eq!(
        error,
        SettingsError::ClientKeyMismatch(rustls::Error::InconsistentKeys(
            InconsistentKeys::KeyMismatch
        ))
    );
}

#[test]
fn tls_settings_never_show_the_client_key() {
    let pki = TestPki::new();
    let client = pki.issue(&["ostrel-node"]);
    let secrets = FakeSecrets::default()
        .with_file(CERT_FILE, client.cert_pem)
        .with_file(KEY_FILE, client.key_pem.clone());

    let shown = format!("{:?}", tls(&with_client_cert(), &secrets));

    for line in client
        .key_pem
        .lines()
        .filter(|line| !line.starts_with("-----"))
    {
        assert!(!shown.contains(line), "{shown}");
    }
    assert_eq!(
        shown,
        "PostgresTls { trust: SystemRoots, client: \"<redacted>\", server_check: Verify, .. }"
    );
}

#[test]
fn tls_failures_say_what_went_wrong() {
    assert_eq!(
        SettingsError::TlsSettingsWithoutTls.to_string(),
        "backend.postgres.tls settings need backend.postgres.tls.enabled"
    );
    assert_eq!(
        SettingsError::CaFileWithInsecureSkipVerify.to_string(),
        "backend.postgres.tls.ca_file is unused while backend.postgres.tls.insecure_skip_verify is set"
    );
    assert_eq!(
        SettingsError::CaFileWithoutCertificates.to_string(),
        "backend.postgres.tls.ca_file holds no PEM certificate"
    );
    assert_eq!(
        SettingsError::ClientCertWithoutCertificates.to_string(),
        "backend.postgres.tls.client_cert.cert_file holds no PEM certificate"
    );
    assert_eq!(
        SettingsError::ClientKeyInvalid.to_string(),
        "backend.postgres.tls.client_cert.key is not a PEM private key"
    );
}

#[test]
fn a_certificate_from_an_unknown_issuer_is_untrusted() {
    let failure = rustls::Error::InvalidCertificate(CertificateError::UnknownIssuer);

    assert_eq!(
        certificate_problem(&failure),
        Some(CertificateProblem::UnknownIssuer)
    );
}

#[test]
fn an_expired_certificate_is_expired() {
    let failures = [
        CertificateError::Expired,
        CertificateError::ExpiredContext {
            time: UnixTime::since_unix_epoch(Duration::from_secs(2)),
            not_after: UnixTime::since_unix_epoch(Duration::from_secs(1)),
        },
    ];

    for failure in failures {
        assert_eq!(
            certificate_problem(&rustls::Error::InvalidCertificate(failure)),
            Some(CertificateProblem::Expired)
        );
    }
}

#[test]
fn a_certificate_for_another_host_names_the_wrong_hostname() {
    let failure = rustls::Error::InvalidCertificate(CertificateError::NotValidForName);

    assert_eq!(
        certificate_problem(&failure),
        Some(CertificateProblem::WrongHostname)
    );
}

#[test]
fn any_other_certificate_failure_is_invalid() {
    let failure = rustls::Error::InvalidCertificate(CertificateError::BadSignature);

    assert_eq!(
        certificate_problem(&failure),
        Some(CertificateProblem::Invalid)
    );
}

#[test]
fn a_tls_failure_that_is_not_about_a_certificate_names_no_problem() {
    assert_eq!(
        certificate_problem(&rustls::Error::HandshakeNotComplete),
        None
    );
}

#[test]
fn rejected_certificates_say_why() {
    assert_eq!(
        CertificateProblem::UnknownIssuer.to_string(),
        "no trusted certificate authority signed it"
    );
    assert_eq!(CertificateProblem::Expired.to_string(), "it has expired");
    assert_eq!(
        CertificateProblem::WrongHostname.to_string(),
        "it does not name the host the node connected to"
    );
    assert_eq!(CertificateProblem::Invalid.to_string(), "it is invalid");
}

#[test]
fn only_verified_tls_connects_without_a_warning() {
    assert_eq!(
        Transport::Plaintext.warning(),
        Some("Postgres connections are not encrypted; enable backend.postgres.tls")
    );
    assert_eq!(
        Transport::Tls(ServerCheck::Skip).warning(),
        Some(
            "Postgres connections do not verify the server certificate; unset backend.postgres.tls.insecure_skip_verify"
        )
    );
    assert_eq!(Transport::Tls(ServerCheck::Verify).warning(), None);
}

#[test]
fn only_verified_tls_listens_without_a_warning() {
    assert_eq!(
        Transport::Plaintext.listen_warning(),
        Some(
            "Postgres listen connections are not encrypted; add sslmode=require to backend.postgres.notifications.url, or enable backend.postgres.tls"
        )
    );
    assert_eq!(
        Transport::Tls(ServerCheck::Skip).listen_warning(),
        Some(
            "Postgres listen connections do not verify the server certificate; unset backend.postgres.tls.insecure_skip_verify"
        )
    );
    assert_eq!(Transport::Tls(ServerCheck::Verify).listen_warning(), None);
}
