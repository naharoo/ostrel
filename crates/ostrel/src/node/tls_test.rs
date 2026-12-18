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
            kind: io::ErrorKind::NotFound,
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
            kind: io::ErrorKind::NotFound,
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

/// A P-521 key, which the TLS library of this node cannot load.
const P521_KEY: &str = "-----BEGIN PRIVATE KEY-----
MIHuAgEAMBAGByqGSM49AgEGBSuBBAAjBIHWMIHTAgEBBEIAg7H97fJdh1BFBf9W
FMx2M6ySS78cIJy/Gum59TGwfIUn7tmppkzX7OqxzerEEJl2zYNWf+P28GfalrCL
GrkPtqGhgYkDgYYABAG1lojtVdAp5iKpBTrxJYnABXRSSsK9GxP3RicBl7TDgFfX
THb/HADh5BrgqWIpbxRBZk+L4Cd5pv61iuqEcaI+YAGpBWf3Z682uF38o/uNMpSu
6+Sl/4REA04isHCd7Pdcx2n5mHWekXwcGVdYQWpss/TGh5eRh0/S1j9fYyyI8thW
ag==
-----END PRIVATE KEY-----
";

#[test]
fn a_key_of_a_kind_the_node_cannot_load_is_not_called_a_mismatch() {
    let dir = tempfile::tempdir().expect("a directory");
    let material = issued("ostrel.test");
    let tls = tls(
        written(dir.path(), "cert.pem", &material.cert_pem),
        written(dir.path(), "key.pem", P521_KEY),
    );

    let refused = acceptor(KEY, &tls).err();

    assert!(
        matches!(&refused, Some(TlsUnusable::Rejected { key, .. }) if key == "listeners[2].tls.key_file"),
        "{refused:?}"
    );
    assert!(
        !refused
            .expect("refused")
            .to_string()
            .contains("does not belong"),
        "a key of a kind the node cannot load was said to belong to another certificate"
    );
}

#[test]
fn a_certificate_that_is_pem_and_not_a_certificate_is_refused_at_the_certificate_file() {
    let dir = tempfile::tempdir().expect("a directory");
    let material = issued("ostrel.test");
    let tls = tls(
        written(
            dir.path(),
            "cert.pem",
            "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
        ),
        written(dir.path(), "key.pem", &material.key_pem),
    );

    let refused = acceptor(KEY, &tls).err();

    assert!(
        matches!(&refused, Some(TlsUnusable::Rejected { key, .. }) if key == "listeners[2].tls.cert_file"),
        "{refused:?}"
    );
}

/// The `tls` of a listener whose files, of a certificate that holds, are in a directory of their own.
fn tls_in(dir: &Path, name: &str) -> ListenerTls {
    let own = dir.join(name);
    std::fs::create_dir(&own).expect("the test's own directory");
    crate::test_support::listener_tls(&own, &issued(&format!("{name}.test")))
}

fn listener_with(tls: Option<ListenerTls>) -> ListenerConfig {
    let mut listener = crate::dev::settings::DevSettings::built_in()
        .config
        .listeners
        .remove(0);
    listener.tls = tls;
    listener
}

#[test]
fn the_acceptors_of_several_listeners_line_up_with_them_and_none_is_made_for_one_without_tls() {
    let dir = tempfile::tempdir().expect("a directory");
    let first = tls_in(dir.path(), "a");
    let last = tls_in(dir.path(), "b");
    let listeners = [
        listener_with(Some(first)),
        listener_with(None),
        listener_with(None),
        listener_with(Some(last)),
    ];

    let made = acceptors(&listeners).expect("every listener's material loads");

    assert_eq!(
        made.iter().map(Option::is_some).collect::<Vec<_>>(),
        [true, false, false, true]
    );
}

#[test]
fn every_listener_whose_material_cannot_be_used_is_reported_at_once_in_the_order_of_the_listeners()
{
    let dir = tempfile::tempdir().expect("a directory");
    let good = tls_in(dir.path(), "good");
    let other = issued("b.test");
    let mismatched = ListenerTls {
        cert_file: written(dir.path(), "cert.pem", &issued("c.test").cert_pem),
        key_file: written(dir.path(), "key.pem", &other.key_pem),
    };
    let missing = dir.path().join("absent.pem");
    let absent = ListenerTls {
        cert_file: missing.clone(),
        key_file: written(dir.path(), "other-key.pem", &other.key_pem),
    };
    let listeners = [
        listener_with(Some(absent)),
        listener_with(Some(good)),
        listener_with(None),
        listener_with(Some(mismatched)),
    ];

    let refused = acceptors(&listeners).err();

    assert_eq!(
        refused,
        Some(TlsProblems(vec![
            TlsUnusable::Unreadable {
                key: "listeners[0].tls.cert_file".to_owned(),
                path: missing,
                kind: io::ErrorKind::NotFound,
            },
            TlsUnusable::KeyMismatch {
                key: "listeners[3].tls.key_file".to_owned(),
            },
        ]))
    );
}

fn loaded_from(dir: &Path, name: &str) -> (Reloadable, ListenerTls) {
    let tls = tls_in(dir, name);
    (
        Reloadable::loaded(KEY, &tls).expect("the material loads"),
        tls,
    )
}

fn rotated_to(tls: &ListenerTls, name: &str) {
    let material = issued(name);
    std::fs::write(&tls.cert_file, &material.cert_pem).expect("the test writes its own file");
    std::fs::write(&tls.key_file, &material.key_pem).expect("the test writes its own file");
}

#[test]
fn material_that_did_not_change_is_not_swapped() {
    let dir = tempfile::tempdir().expect("a directory");
    let (reloadable, _tls) = loaded_from(dir.path(), "a.test");

    assert_eq!(reloadable.reload(), Reload::Unchanged);
}

#[test]
fn material_that_changed_and_loads_replaces_the_acceptor() {
    let dir = tempfile::tempdir().expect("a directory");
    let (reloadable, tls) = loaded_from(dir.path(), "a.test");
    rotated_to(&tls, "a.test");

    assert_eq!(reloadable.reload(), Reload::Replaced);
    assert_eq!(
        reloadable.reload(),
        Reload::Unchanged,
        "the new material is the one held now"
    );
}

#[test]
fn a_certificate_that_is_no_certificate_keeps_the_acceptor_and_says_which_file_is_at_fault() {
    let dir = tempfile::tempdir().expect("a directory");
    let (reloadable, tls) = loaded_from(dir.path(), "a.test");
    std::fs::write(&tls.cert_file, "this is no certificate").expect("written");

    assert_eq!(
        reloadable.reload(),
        Reload::Kept(TlsUnusable::NoCertificate {
            key: "listeners[2].tls.cert_file".to_owned(),
            path: tls.cert_file,
        })
    );
}

#[test]
fn a_key_that_does_not_belong_to_the_new_certificate_keeps_the_acceptor() {
    let dir = tempfile::tempdir().expect("a directory");
    let (reloadable, tls) = loaded_from(dir.path(), "a.test");
    std::fs::write(&tls.cert_file, issued("b.test").cert_pem).expect("written");

    assert_eq!(
        reloadable.reload(),
        Reload::Kept(TlsUnusable::KeyMismatch {
            key: "listeners[2].tls.key_file".to_owned(),
        })
    );
}

#[test]
fn a_file_that_vanished_keeps_the_acceptor_and_comes_back_as_the_same_material_unchanged() {
    let dir = tempfile::tempdir().expect("a directory");
    let (reloadable, tls) = loaded_from(dir.path(), "a.test");
    let kept = std::fs::read_to_string(&tls.key_file).expect("the key");
    std::fs::remove_file(&tls.key_file).expect("the key is removed");

    assert_eq!(
        reloadable.reload(),
        Reload::Kept(TlsUnusable::Unreadable {
            key: "listeners[2].tls.key_file".to_owned(),
            path: tls.key_file.clone(),
            kind: io::ErrorKind::NotFound,
        })
    );
    std::fs::write(&tls.key_file, kept).expect("written");
    assert_eq!(reloadable.reload(), Reload::Unchanged);
}

#[test]
fn material_that_was_refused_loads_once_it_is_fixed() {
    let dir = tempfile::tempdir().expect("a directory");
    let (reloadable, tls) = loaded_from(dir.path(), "a.test");
    std::fs::write(&tls.cert_file, "this is no certificate").expect("written");
    assert!(matches!(reloadable.reload(), Reload::Kept(_)));

    rotated_to(&tls, "a.test");

    assert_eq!(reloadable.reload(), Reload::Replaced);
}

#[test]
fn an_acceptor_made_from_no_files_never_reloads() {
    let dir = tempfile::tempdir().expect("a directory");
    let tls = tls_in(dir.path(), "a.test");
    let fixed = Reloadable::from(acceptor(KEY, &tls).expect("the material loads"));
    rotated_to(&tls, "b.test");

    assert_eq!(fixed.reload(), Reload::Unchanged);
}

#[test]
fn a_refusal_is_logged_once_for_the_same_bad_material_and_again_for_other() {
    let dir = tempfile::tempdir().expect("a directory");
    let (reloadable, tls) = loaded_from(dir.path(), "a.test");
    let (logs, _guard) = crate::test_support::logging();

    std::fs::write(&tls.cert_file, "this is no certificate").expect("written");
    let _first = reloadable.reload();
    let _second = reloadable.reload();
    let once = logs.text().matches("could not be reloaded").count();
    std::fs::write(&tls.cert_file, "no certificate either").expect("written");
    let _third = reloadable.reload();

    assert_eq!(once, 1, "{}", logs.text());
    assert_eq!(
        logs.text().matches("could not be reloaded").count(),
        2,
        "{}",
        logs.text()
    );
    assert!(logs.text().contains("WARN"), "{}", logs.text());
    assert!(
        logs.text().contains("listeners[2].tls.cert_file"),
        "{}",
        logs.text()
    );
}

#[test]
fn a_file_that_stays_unreadable_is_said_once_however_many_looks_find_it_so() {
    let dir = tempfile::tempdir().expect("a directory");
    let (reloadable, tls) = loaded_from(dir.path(), "a.test");
    let (logs, _guard) = crate::test_support::logging();
    std::fs::remove_file(&tls.key_file).expect("the key is removed");

    let _first = reloadable.reload();
    let _second = reloadable.reload();
    let _third = reloadable.reload();

    assert_eq!(
        logs.text().matches("could not be reloaded").count(),
        1,
        "{}",
        logs.text()
    );
}

#[test]
fn a_fault_that_comes_back_after_another_is_said_again_though_its_material_was_seen_before() {
    let dir = tempfile::tempdir().expect("a directory");
    let (reloadable, tls) = loaded_from(dir.path(), "a.test");
    let key = std::fs::read(&tls.key_file).expect("the key is read");
    std::fs::write(&tls.cert_file, "this is no certificate").expect("written");
    let first = reloadable.reload();
    std::fs::remove_file(&tls.key_file).expect("the key is removed");
    let unreadable = reloadable.reload();
    let (logs, _guard) = crate::test_support::logging();
    std::fs::write(&tls.key_file, key).expect("the key comes back");

    let returned = reloadable.reload();

    assert!(matches!(first, Reload::Kept(_)), "{first:?}");
    assert!(matches!(unreadable, Reload::Kept(_)), "{unreadable:?}");
    assert!(
        matches!(&returned, Reload::Kept(problem) if problem.to_string().contains("a.test")),
        "{returned:?}"
    );
    assert_eq!(
        logs.text().matches("could not be reloaded").count(),
        1,
        "the certificate that is no certificate is the fault again: {}",
        logs.text()
    );
}

#[test]
fn a_look_that_is_going_on_is_not_begun_again_from_within_it() {
    let dir = tempfile::tempdir().expect("a directory");
    let (reloadable, _tls) = loaded_from(dir.path(), "a.test");

    let outer = reloadable.unless_going_on(|| {
        assert_eq!(reloadable.reload_unless_going_on(), None);
        assert_eq!(reloadable.looks(), 0, "the refused look is not counted");
        Reload::Unchanged
    });

    assert_eq!(outer, Some(Reload::Unchanged));
    assert_eq!(reloadable.looks(), 1);
    assert_eq!(
        reloadable.reload_unless_going_on(),
        Some(Reload::Unchanged),
        "the next look is begun once the one going on has ended"
    );
    assert_eq!(reloadable.looks(), 2);
}

#[test]
fn a_look_that_panics_does_not_keep_the_next_from_being_begun() {
    let dir = tempfile::tempdir().expect("a directory");
    let (reloadable, _tls) = loaded_from(dir.path(), "a.test");

    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        reloadable.unless_going_on(|| panic!("the read of the files blew up"))
    }));

    assert!(panicked.is_err());
    assert_eq!(
        reloadable.looks(),
        0,
        "a look that did not end is not counted"
    );
    assert_eq!(reloadable.reload_unless_going_on(), Some(Reload::Unchanged));
}
