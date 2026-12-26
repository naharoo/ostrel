use std::io;
use std::path::PathBuf;

use ostrel_config::{BackendClientCertConfig, SecretRef, SecretResolutionError};
use redis::RedisError;
use rustls::pki_types::{UnixTime, pem};
use rustls::{AlertDescription, CertificateError, InconsistentKeys, InvalidMessage};

use super::*;
use crate::test_support::{FakeSecrets, TestPki};

const CA_FILE: &str = "/etc/ostrel/redis-ca.pem";
const CERT_FILE: &str = "/etc/ostrel/redis-client.pem";
const KEY_FILE: &str = "/run/secrets/redis-client.key";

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
) -> Result<Option<RedisTls>, SettingsError> {
    secrets.as_source(|source| RedisTls::from_config(config, source))
}

fn tls(config: &BackendTlsConfig, secrets: &FakeSecrets) -> RedisTls {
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
    assert_eq!(tls.certificates.root_cert, None);
    assert!(tls.certificates.client_tls.is_none());
}

#[test]
fn system_roots_verify_the_server_and_present_no_client_certificate() {
    let tls = RedisTls::system_roots();

    assert_eq!(tls.server_check, ServerCheck::Verify);
    assert_eq!(tls.certificates.root_cert, None);
    assert!(tls.certificates.client_tls.is_none());
}

#[test]
fn a_ca_file_replaces_the_system_roots() {
    let pki = TestPki::new();
    let secrets = FakeSecrets::default().with_file(CA_FILE, pki.ca_pem());

    let tls = tls(&with_ca_file(), &secrets);

    assert_eq!(tls.server_check, ServerCheck::Verify);
    assert_eq!(tls.certificates.root_cert, Some(pki.ca_pem().into_bytes()));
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

    let presented = tls.certificates.client_tls.expect("a client certificate");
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
            key: SecretRef::Env("OSTREL_REDIS_CLIENT_KEY".to_owned()),
        }),
        ..enabled()
    };
    let secrets = FakeSecrets::default()
        .with_file(CERT_FILE, client.cert_pem)
        .with_env("OSTREL_REDIS_CLIENT_KEY", &client.key_pem);

    let tls = tls(&config, &secrets);

    let presented = tls.certificates.client_tls.expect("a client certificate");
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
        "RedisTls { certificates: TlsCertificates { client_tls: \"<redacted>\", root_cert: \"not set\" }, server_check: Verify }"
    );
}

#[test]
fn tls_failures_say_what_went_wrong() {
    assert_eq!(
        SettingsError::TlsSettingsWithoutTls.to_string(),
        "backend.redis.tls settings need backend.redis.tls.enabled"
    );
    assert_eq!(
        SettingsError::CaFileWithInsecureSkipVerify.to_string(),
        "backend.redis.tls.ca_file is unused while backend.redis.tls.insecure_skip_verify is set"
    );
    assert_eq!(
        SettingsError::CaFileWithoutCertificates.to_string(),
        "backend.redis.tls.ca_file holds no PEM certificate"
    );
    assert_eq!(
        SettingsError::ClientCertWithoutCertificates.to_string(),
        "backend.redis.tls.client_cert.cert_file holds no PEM certificate"
    );
    assert_eq!(
        SettingsError::CaFileUntrustworthy(rustls::Error::InvalidCertificate(
            CertificateError::BadEncoding
        ))
        .to_string(),
        "backend.redis.tls.ca_file holds a certificate that cannot be trusted as an authority"
    );
    assert_eq!(
        SettingsError::ClientKeyInvalid.to_string(),
        "backend.redis.tls.client_cert.key is not a PEM private key"
    );
    assert_eq!(
        SettingsError::ClientKeyMismatch(rustls::Error::InconsistentKeys(
            InconsistentKeys::KeyMismatch
        ))
        .to_string(),
        "backend.redis.tls.client_cert.key is not the key of the certificate in cert_file"
    );
}

fn tls_failure(error: rustls::Error) -> RedisError {
    RedisError::from(io::Error::new(io::ErrorKind::InvalidData, error))
}

fn rejected_certificate(error: CertificateError) -> (CertificateProblem, RedisError) {
    let failure = tls_failure(rustls::Error::InvalidCertificate(error));
    let error = connect_error(failure.clone());
    let ConnectError::ServerCertificateRejected { problem, source } = &error else {
        panic!("expected a rejected certificate, got {error:?}");
    };
    assert_eq!(source.to_string(), failure.to_string());
    (*problem, source.clone())
}

#[test]
fn a_certificate_from_an_unknown_issuer_is_rejected_as_untrusted() {
    let (problem, _) = rejected_certificate(CertificateError::UnknownIssuer);

    assert_eq!(problem, CertificateProblem::UnknownIssuer);
}

#[test]
fn an_expired_certificate_is_rejected_as_expired() {
    let epoch = UnixTime::since_unix_epoch(std::time::Duration::ZERO);

    let (plain, _) = rejected_certificate(CertificateError::Expired);
    let (with_context, _) = rejected_certificate(CertificateError::ExpiredContext {
        time: UnixTime::now(),
        not_after: epoch,
    });

    assert_eq!(plain, CertificateProblem::Expired);
    assert_eq!(with_context, CertificateProblem::Expired);
}

#[test]
fn a_certificate_for_another_host_is_rejected_as_wrong_hostname() {
    let (plain, _) = rejected_certificate(CertificateError::NotValidForName);
    let (with_context, _) = rejected_certificate(CertificateError::NotValidForNameContext {
        expected: rustls::pki_types::ServerName::try_from("redis-0")
            .unwrap()
            .to_owned(),
        presented: vec!["DnsName(\"elsewhere\")".to_owned()],
    });

    assert_eq!(plain, CertificateProblem::WrongHostname);
    assert_eq!(with_context, CertificateProblem::WrongHostname);
}

#[test]
fn any_other_certificate_failure_is_rejected_as_invalid() {
    let (revoked, _) = rejected_certificate(CertificateError::Revoked);
    let (bad_encoding, _) = rejected_certificate(CertificateError::BadEncoding);

    assert_eq!(revoked, CertificateProblem::Invalid);
    assert_eq!(bad_encoding, CertificateProblem::Invalid);
}

#[test]
fn any_other_tls_failure_is_a_failed_handshake() {
    let failures = [
        rustls::Error::InvalidMessage(InvalidMessage::InvalidContentType),
        rustls::Error::AlertReceived(AlertDescription::CertificateRequired),
    ];

    for failure in failures {
        let failure = tls_failure(failure);

        let error = connect_error(failure.clone());

        let ConnectError::TlsHandshakeFailed { source } = &error else {
            panic!("expected a failed TLS handshake, got {error:?}");
        };
        assert_eq!(source.to_string(), failure.to_string());
    }
}

#[test]
fn a_failure_without_tls_leaves_redis_unreachable() {
    let refused = RedisError::from(io::Error::from(io::ErrorKind::ConnectionRefused));

    let error = connect_error(refused.clone());

    let ConnectError::Unreachable { source } = &error else {
        panic!("expected an unreachable Redis, got {error:?}");
    };
    assert_eq!(source.to_string(), refused.to_string());
}

#[test]
fn an_io_failure_that_carries_no_tls_error_leaves_redis_unreachable() {
    let failure = RedisError::from(io::Error::new(
        io::ErrorKind::InvalidData,
        "not a TLS error",
    ));

    let error = connect_error(failure.clone());

    let ConnectError::Unreachable { source } = &error else {
        panic!("expected an unreachable Redis, got {error:?}");
    };
    assert_eq!(source.to_string(), failure.to_string());
}

#[test]
fn failures_that_carry_no_io_error_leave_redis_unreachable() {
    let failures = [
        RedisError::from((redis::ErrorKind::Io, "lost without a cause")),
        RedisError::from(
            rustls::pki_types::ServerName::try_from("not a host name!")
                .expect_err("an invalid DNS name"),
        ),
        redis::make_extension_error("BUSY".to_owned(), None),
    ];

    for failure in failures {
        let error = connect_error(failure.clone());

        let ConnectError::Unreachable { source } = &error else {
            panic!("expected an unreachable Redis, got {error:?}");
        };
        assert_eq!(source.to_string(), failure.to_string());
    }
}

#[test]
fn rejected_certificates_say_why() {
    let error = connect_error(tls_failure(rustls::Error::InvalidCertificate(
        CertificateError::Expired,
    )));

    assert_eq!(
        error.to_string(),
        "Redis presented a TLS certificate the node rejects: it has expired"
    );
    assert_eq!(
        CertificateProblem::UnknownIssuer.to_string(),
        "no trusted certificate authority signed it"
    );
    assert_eq!(
        CertificateProblem::WrongHostname.to_string(),
        "it does not name the host the node connected to"
    );
    assert_eq!(CertificateProblem::Invalid.to_string(), "it is invalid");
    assert_eq!(
        connect_error(tls_failure(rustls::Error::InvalidMessage(
            InvalidMessage::InvalidContentType
        )))
        .to_string(),
        "the TLS handshake with Redis failed"
    );
}

#[test]
fn only_verified_tls_connects_without_a_warning() {
    assert_eq!(
        Transport::Plaintext.warning(),
        Some("Redis connections are not encrypted; enable backend.redis.tls")
    );
    assert_eq!(
        Transport::Tls(ServerCheck::Skip).warning(),
        Some(
            "Redis connections do not verify the server certificate; unset backend.redis.tls.insecure_skip_verify"
        )
    );
    assert_eq!(Transport::Tls(ServerCheck::Verify).warning(), None);
}
