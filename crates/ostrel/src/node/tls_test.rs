use std::path::{Path, PathBuf};

use ostrel_config::ListenerTls;

use super::*;
use crate::test_support::issued;

fn written(dir: &Path, file: &str, text: &str) -> PathBuf {
    let path = dir.join(file);
    std::fs::write(&path, text).expect("the test writes its own file");
    path
}

fn tls(cert: PathBuf, key: PathBuf) -> ListenerTls {
    ListenerTls {
        cert_file: cert,
        key_file: key,
    }
}

const KEY: &str = "listeners[2]";

#[test]
fn a_certificate_and_the_key_it_belongs_to_make_an_acceptor() {
    let dir = tempfile::tempdir().expect("a directory");
    let material = issued("ostrel.test");
    let tls = tls(
        written(dir.path(), "cert.pem", &material.cert_pem),
        written(dir.path(), "key.pem", &material.key_pem),
    );

    assert!(acceptor(KEY, &tls).is_ok());
}

#[test]
fn a_certificate_file_that_does_not_exist_is_refused_at_its_own_key() {
    let dir = tempfile::tempdir().expect("a directory");
    let material = issued("ostrel.test");
    let missing = dir.path().join("absent.pem");
    let tls = tls(
        missing.clone(),
        written(dir.path(), "key.pem", &material.key_pem),
    );

    assert_eq!(
        acceptor(KEY, &tls).err(),
        Some(TlsUnusable::Unreadable {
            key: "listeners[2].tls.cert_file".to_owned(),
            path: missing,
            kind: std::io::ErrorKind::NotFound,
        })
    );
}

#[test]
fn a_key_file_that_does_not_exist_is_refused_at_its_own_key() {
    let dir = tempfile::tempdir().expect("a directory");
    let material = issued("ostrel.test");
    let missing = dir.path().join("absent.key");
    let tls = tls(
        written(dir.path(), "cert.pem", &material.cert_pem),
        missing.clone(),
    );

    assert_eq!(
        acceptor(KEY, &tls).err(),
        Some(TlsUnusable::Unreadable {
            key: "listeners[2].tls.key_file".to_owned(),
            path: missing,
            kind: std::io::ErrorKind::NotFound,
        })
    );
}

#[test]
fn a_certificate_file_with_no_certificate_in_it_is_refused() {
    let dir = tempfile::tempdir().expect("a directory");
    let material = issued("ostrel.test");
    let empty = written(dir.path(), "cert.pem", "not a certificate\n");
    let tls = tls(
        empty.clone(),
        written(dir.path(), "key.pem", &material.key_pem),
    );

    assert_eq!(
        acceptor(KEY, &tls).err(),
        Some(TlsUnusable::NoCertificate {
            key: "listeners[2].tls.cert_file".to_owned(),
            path: empty,
        })
    );
}

#[test]
fn a_key_file_with_no_private_key_in_it_is_refused() {
    let dir = tempfile::tempdir().expect("a directory");
    let material = issued("ostrel.test");
    let no_key = written(dir.path(), "key.pem", "not a key\n");
    let tls = tls(
        written(dir.path(), "cert.pem", &material.cert_pem),
        no_key.clone(),
    );

    assert_eq!(
        acceptor(KEY, &tls).err(),
        Some(TlsUnusable::NoPrivateKey {
            key: "listeners[2].tls.key_file".to_owned(),
            path: no_key,
        })
    );
}

#[test]
fn a_key_that_is_not_the_one_of_the_certificate_is_refused_at_the_key_file() {
    let dir = tempfile::tempdir().expect("a directory");
    let material = issued("ostrel.test");
    let other = issued("elsewhere.test");
    let tls = tls(
        written(dir.path(), "cert.pem", &material.cert_pem),
        written(dir.path(), "key.pem", &other.key_pem),
    );

    assert_eq!(
        acceptor(KEY, &tls).err(),
        Some(TlsUnusable::KeyMismatch {
            key: "listeners[2].tls.key_file".to_owned(),
        })
    );
}

#[test]
fn a_refusal_names_the_key_and_the_file_and_never_the_contents() {
    let dir = tempfile::tempdir().expect("a directory");
    let material = issued("ostrel.test");
    let secret = "-----BEGIN NOTHING-----\nsecret words\n";
    let no_key = written(dir.path(), "key.pem", secret);
    let tls = tls(written(dir.path(), "cert.pem", &material.cert_pem), no_key);

    let message = acceptor(KEY, &tls).err().expect("refused").to_string();

    assert!(
        message.starts_with("listeners[2].tls.key_file: "),
        "the key leads: {message}"
    );
    assert!(message.contains("key.pem"), "the file is named: {message}");
    assert!(
        !message.contains("secret words"),
        "no content of the file is shown: {message}"
    );
}
