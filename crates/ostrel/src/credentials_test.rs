use super::*;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use std::os::unix::fs::PermissionsExt as _;

use serde_json::json;

const SERVER: &str = "https://ostrel.acme.com";
const OTHER: &str = "http://127.0.0.1:7600";
const ISSUER: &str = "https://idp.acme.com";

fn credential(access: &str, expires: i64, refresh: Option<&str>) -> Credential {
    Credential {
        access: Token::new(access.to_owned()),
        expires_at_unix: Some(expires),
        issuer: ISSUER.to_owned(),
        refresh: refresh.map(|text| RefreshToken::new(text.to_owned())),
    }
}

fn store_in(directory: &Path) -> CredentialStore {
    CredentialStore::at(directory.join("ostrel").join("credentials.json"))
}

fn mode_of(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn environment(pairs: &[(&'static str, &Path)]) -> impl Fn(&str) -> Option<OsString> + use<> {
    let pairs: Vec<(&'static str, OsString)> = pairs
        .iter()
        .map(|(name, value)| (*name, value.as_os_str().to_owned()))
        .collect();
    move |name| {
        pairs
            .iter()
            .find(|(candidate, _)| *candidate == name)
            .map(|(_, value)| value.clone())
    }
}

fn read_json(path: &Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn the_file_lives_under_xdg_config_home_when_it_is_set() {
    let env = environment(&[
        ("XDG_CONFIG_HOME", Path::new("/xdg")),
        ("HOME", Path::new("/home/me")),
    ]);

    let store = CredentialStore::in_environment(&env).unwrap();

    assert_eq!(store.path(), Path::new("/xdg/ostrel/credentials.json"));
}

#[test]
fn the_file_lives_under_dot_config_of_the_home_otherwise() {
    let env = environment(&[("HOME", Path::new("/home/me"))]);

    let store = CredentialStore::in_environment(&env).unwrap();

    assert_eq!(
        store.path(),
        Path::new("/home/me/.config/ostrel/credentials.json")
    );
}

#[test]
fn an_empty_xdg_config_home_counts_as_unset() {
    let env = environment(&[
        ("XDG_CONFIG_HOME", Path::new("")),
        ("HOME", Path::new("/home/me")),
    ]);

    let store = CredentialStore::in_environment(&env).unwrap();

    assert_eq!(
        store.path(),
        Path::new("/home/me/.config/ostrel/credentials.json")
    );
}

#[test]
fn with_neither_variable_there_is_no_place_for_the_file() {
    let refusal = CredentialStore::in_environment(&|_| None).unwrap_err();

    assert_eq!(
        refusal.to_string(),
        "no place for the credentials: set `XDG_CONFIG_HOME` or `HOME`"
    );
}

#[test]
fn a_server_never_logged_in_to_has_no_credential() {
    let directory = tempfile::tempdir().unwrap();

    assert!(store_in(directory.path()).find(SERVER).unwrap().is_none());
}

#[test]
fn a_credential_is_written_as_the_document_the_format_names() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());

    store
        .put(
            SERVER,
            &credential("access-1", 1_800_000_000, Some("refresh-1")),
        )
        .unwrap();

    assert_eq!(
        read_json(store.path()),
        json!({"servers": {SERVER: {
            "accessToken": "access-1",
            "expiresAtUnix": 1_800_000_000,
            "issuer": ISSUER,
            "refreshToken": "refresh-1",
        }}})
    );
}

#[test]
fn a_credential_without_a_refresh_token_writes_none() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());

    store.put(SERVER, &credential("access-1", 5, None)).unwrap();

    assert_eq!(
        read_json(store.path()),
        json!({"servers": {SERVER: {"accessToken": "access-1", "expiresAtUnix": 5, "issuer": ISSUER}}})
    );
}

#[test]
fn the_file_is_private_to_its_owner_in_a_directory_that_is_too() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());

    store.put(SERVER, &credential("a", 1, Some("r"))).unwrap();

    assert_eq!(mode_of(store.path()), 0o600);
    assert_eq!(mode_of(store.path().parent().unwrap()), 0o700);
}

#[test]
fn a_rewrite_keeps_the_file_private_and_leaves_no_other_file_behind() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());
    store.put(SERVER, &credential("a", 1, None)).unwrap();

    store.put(SERVER, &credential("b", 2, None)).unwrap();

    assert_eq!(mode_of(store.path()), 0o600);
    let names: Vec<PathBuf> = std::fs::read_dir(store.path().parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(names, vec![store.path().to_path_buf()]);
}

#[test]
fn two_servers_live_in_one_file_and_are_found_apart() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());

    store
        .put(SERVER, &credential("one", 10, Some("r1")))
        .unwrap();
    store.put(OTHER, &credential("two", 20, None)).unwrap();

    let first = store.find(SERVER).unwrap().unwrap();
    let second = store.find(OTHER).unwrap().unwrap();
    assert_eq!(
        (
            first.access.bearer(),
            first.expires_at_unix.unwrap(),
            first.refresh.as_ref().map(RefreshToken::secret)
        ),
        ("one", 10, Some("r1"))
    );
    assert_eq!(
        (
            second.access.bearer(),
            second.expires_at_unix.unwrap(),
            second.refresh.map(|r| r.secret().to_owned())
        ),
        ("two", 20, None)
    );
}

#[test]
fn a_second_login_to_a_server_replaces_its_entry_and_leaves_the_other() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());
    store
        .put(SERVER, &credential("old", 10, Some("old-r")))
        .unwrap();
    store.put(OTHER, &credential("kept", 20, None)).unwrap();

    store.put(SERVER, &credential("new", 30, None)).unwrap();

    assert_eq!(
        read_json(store.path()),
        json!({"servers": {
            SERVER: {"accessToken": "new", "expiresAtUnix": 30, "issuer": ISSUER},
            OTHER: {"accessToken": "kept", "expiresAtUnix": 20, "issuer": ISSUER},
        }})
    );
}

#[test]
fn a_file_others_can_read_is_refused_when_read() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());
    store.put(SERVER, &credential("a", 1, None)).unwrap();
    std::fs::set_permissions(store.path(), std::fs::Permissions::from_mode(0o644)).unwrap();

    let refusal = store.find(SERVER).unwrap_err();

    let path = store.path().display();
    assert_eq!(
        refusal.to_string(),
        format!(
            "the credentials file `{path}` is accessible to others (mode 0644): run `chmod 600 {path}`"
        )
    );
}

#[test]
fn a_file_the_group_can_write_is_refused_too() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());
    store.put(SERVER, &credential("a", 1, None)).unwrap();
    std::fs::set_permissions(store.path(), std::fs::Permissions::from_mode(0o620)).unwrap();

    let refusal = store.find(SERVER).unwrap_err();

    assert!(matches!(
        refusal,
        CredentialError::TooWide { mode: 0o620, .. }
    ));
}

#[test]
fn a_file_others_can_read_is_not_written_over() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());
    store.put(SERVER, &credential("a", 1, None)).unwrap();
    std::fs::set_permissions(store.path(), std::fs::Permissions::from_mode(0o644)).unwrap();
    let before = std::fs::read(store.path()).unwrap();

    let refusal = store.put(OTHER, &credential("b", 2, None)).unwrap_err();

    assert!(matches!(
        refusal,
        CredentialError::TooWide { mode: 0o644, .. }
    ));
    assert_eq!(std::fs::read(store.path()).unwrap(), before);
}

#[test]
fn a_file_that_is_not_the_format_is_refused_without_quoting_it() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());
    store.put(SERVER, &credential("a", 1, None)).unwrap();
    std::fs::write(store.path(), "{\"servers\": {\"s\": {\"accessToken\": \"planted-secret\", \"expiresAtUnix\": \"soon\"}}}").unwrap();

    let refusal = store.find(SERVER).unwrap_err();

    let path = store.path().display();
    let text = refusal.to_string();
    assert_eq!(
        text,
        format!(
            "the credentials file `{path}` is not in the format `ostrel ctl login` writes (line 1, column 75): remove it and log in again"
        )
    );
    assert!(!text.contains("planted-secret"));
}

#[test]
fn forgetting_a_server_keeps_the_others() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());
    store.put(SERVER, &credential("one", 10, None)).unwrap();
    store.put(OTHER, &credential("two", 20, None)).unwrap();

    store.forget(SERVER).unwrap();

    assert!(store.find(SERVER).unwrap().is_none());
    assert_eq!(store.find(OTHER).unwrap().unwrap().access.bearer(), "two");
    assert_eq!(mode_of(store.path()), 0o600);
}

#[test]
fn forgetting_the_last_server_removes_the_file() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());
    store.put(SERVER, &credential("one", 10, None)).unwrap();

    store.forget(SERVER).unwrap();

    assert!(!store.path().exists());
}

#[test]
fn forgetting_a_server_with_no_entry_changes_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());
    store.put(OTHER, &credential("two", 20, None)).unwrap();
    let before = std::fs::read(store.path()).unwrap();

    store.forget(SERVER).unwrap();

    assert_eq!(std::fs::read(store.path()).unwrap(), before);
}

#[test]
fn forgetting_with_no_file_succeeds_and_creates_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());

    store.forget(SERVER).unwrap();

    assert!(!store.path().exists());
    assert!(!store.path().parent().unwrap().exists());
}

#[test]
fn forgetting_in_a_file_others_can_read_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());
    store.put(SERVER, &credential("a", 1, None)).unwrap();
    std::fs::set_permissions(store.path(), std::fs::Permissions::from_mode(0o666)).unwrap();

    let refusal = store.forget(SERVER).unwrap_err();

    assert!(matches!(
        refusal,
        CredentialError::TooWide { mode: 0o666, .. }
    ));
    assert!(store.path().exists());
}

#[test]
fn no_debug_output_holds_a_token() {
    let held = credential("access-secret", 1, Some("refresh-secret"));

    let shown = format!("{held:?} {held:#?} {:?}", held.refresh);

    assert!(!shown.contains("access-secret"));
    assert!(!shown.contains("refresh-secret"));
    assert_eq!(
        format!("{:?}", RefreshToken::new("x".to_owned())),
        "RefreshToken(<redacted>)"
    );
}

#[test]
fn an_expired_login_says_to_log_in_again() {
    let refusal = CredentialError::Expired {
        server: SERVER.to_owned(),
    };

    assert_eq!(
        refusal.to_string(),
        "the login to `https://ostrel.acme.com` has expired: run `ostrel ctl login`"
    );
}

#[test]
fn a_login_that_names_no_expiry_is_written_without_one_and_read_back_without_one() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());
    let mut held = credential("access-1", 0, Some("refresh-1"));
    held.expires_at_unix = None;

    store.put(SERVER, &held).unwrap();

    assert_eq!(
        read_json(store.path()),
        json!({"servers": {SERVER: {"accessToken": "access-1", "refreshToken": "refresh-1", "issuer": ISSUER}}})
    );
    assert_eq!(store.find(SERVER).unwrap(), Some(held));
}

#[test]
fn a_file_whose_login_names_no_issuer_is_refused_as_malformed() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());
    store.put(SERVER, &credential("a", 1, None)).unwrap();
    std::fs::write(
        store.path(),
        "{\"servers\": {\"s\": {\"accessToken\": \"planted-secret\", \"expiresAtUnix\": 1}}}",
    )
    .unwrap();

    let refusal = store.find("s").unwrap_err();

    assert!(
        matches!(refusal, CredentialError::Malformed { .. }),
        "{refusal}"
    );
    assert!(!refusal.to_string().contains("planted-secret"));
}

#[test]
fn the_staged_file_is_private_when_it_is_created_and_the_credentials_file_is_not_yet_replaced() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());
    let document = Document {
        servers: BTreeMap::from([(
            SERVER.to_owned(),
            Stored::from(&credential("secret-access", 1, Some("secret-refresh"))),
        )]),
    };

    let staged = store.stage(&document).unwrap();

    assert_eq!(mode_of(&staged), 0o600);
    assert_eq!(mode_of(staged.parent().unwrap()), 0o700);
    assert!(!store.path().exists());
    assert_eq!(
        read_json(&staged),
        json!({"servers": {SERVER: {"accessToken": "secret-access", "expiresAtUnix": 1, "issuer": ISSUER, "refreshToken": "secret-refresh"}}})
    );
}

#[test]
fn a_write_that_cannot_replace_the_file_leaves_no_staged_file_behind() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());
    std::fs::create_dir_all(store.path()).unwrap();
    std::fs::set_permissions(
        store.path().parent().unwrap(),
        std::fs::Permissions::from_mode(0o700),
    )
    .unwrap();

    let refusal = store.store(&Document::default()).unwrap_err();

    assert!(
        matches!(
            refusal,
            CredentialError::Io {
                action: "written",
                ..
            }
        ),
        "{refusal}"
    );
    let left: Vec<_> = std::fs::read_dir(store.path().parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left, vec![OsString::from("credentials.json")]);
}

#[test]
fn a_file_larger_than_the_bound_is_refused_as_malformed_rather_than_read_whole() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());
    store.put(SERVER, &credential("a", 1, None)).unwrap();
    let padded = format!("{{\"servers\":{}{{}}}}", " ".repeat((1 << 20) + 1));
    std::fs::write(store.path(), padded).unwrap();

    let refusal = store.find(SERVER).unwrap_err();

    assert!(
        matches!(refusal, CredentialError::Malformed { .. }),
        "{refusal}"
    );
}

#[test]
fn one_server_is_one_entry_however_it_is_written() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());
    store
        .put("https://Ostrel.Acme.com:443/", &credential("one", 10, None))
        .unwrap();

    assert_eq!(
        read_json(store.path()),
        json!({"servers": {"https://ostrel.acme.com": {"accessToken": "one", "expiresAtUnix": 10, "issuer": ISSUER}}})
    );
    for written in [
        "https://ostrel.acme.com",
        "https://ostrel.acme.com/",
        "HTTPS://OSTREL.ACME.COM:443/",
        "https://ostrel.acme.com//",
    ] {
        let found = store.find(written).unwrap();
        assert_eq!(
            found.and_then(|login| login.expires_at_unix),
            Some(10),
            "{written}"
        );
    }
    store.forget("HTTPS://ostrel.acme.com:443").unwrap();
    assert!(!store.path().exists());
}

#[test]
fn a_port_that_is_not_the_default_and_a_path_make_another_server() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());
    store
        .put("https://ostrel.acme.com/", &credential("one", 10, None))
        .unwrap();

    for other in [
        "https://ostrel.acme.com:8443",
        "http://ostrel.acme.com",
        "https://ostrel.acme.com/ctl",
    ] {
        assert!(store.find(other).unwrap().is_none(), "{other}");
    }
}

#[test]
fn a_server_is_one_entry_with_or_without_its_trailing_slash() {
    let directory = tempfile::tempdir().unwrap();
    let store = store_in(directory.path());

    store
        .put("https://ostrel.acme.com/", &credential("one", 10, None))
        .unwrap();

    assert_eq!(
        read_json(store.path()),
        json!({"servers": {"https://ostrel.acme.com": {"accessToken": "one", "expiresAtUnix": 10, "issuer": ISSUER}}})
    );
    assert!(store.find("https://ostrel.acme.com").unwrap().is_some());
    store.forget("https://ostrel.acme.com//").unwrap();
    assert!(!store.path().exists());
}

mod directory {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn existing_directory(base: &Path, mode: u32) -> CredentialStore {
        let store = store_in(base);
        let directory = store.path().parent().unwrap().to_owned();
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(mode)).unwrap();
        store
    }

    #[test]
    fn a_relative_xdg_config_home_is_ignored() {
        let env = environment(&[
            ("XDG_CONFIG_HOME", Path::new("relative/config")),
            ("HOME", Path::new("/home/me")),
        ]);

        let store = CredentialStore::in_environment(&env).unwrap();

        assert_eq!(
            store.path(),
            Path::new("/home/me/.config/ostrel/credentials.json")
        );
    }

    #[test]
    fn a_relative_xdg_config_home_with_no_home_is_no_place_for_the_file() {
        let env = environment(&[("XDG_CONFIG_HOME", Path::new("relative/config"))]);

        let refusal = CredentialStore::in_environment(&env).unwrap_err();

        assert!(matches!(refusal, CredentialError::NoHome), "{refusal}");
    }

    #[test]
    fn an_existing_directory_others_can_enter_is_refused_by_every_operation() {
        for mode in [0o755, 0o710, 0o770, 0o701] {
            let base = tempfile::tempdir().unwrap();
            let store = existing_directory(base.path(), mode);
            let directory = store.path().parent().unwrap().to_owned();
            let expected = format!(
                "the credentials directory `{0}` is accessible to others (mode {mode:04o}): run `chmod 700 {0}`",
                directory.display()
            );

            let put = store.put(SERVER, &credential("a", 1, None)).unwrap_err();
            let find = store.find(SERVER).unwrap_err();
            let forget = store.forget(SERVER).unwrap_err();

            for refusal in [put, find, forget] {
                assert_eq!(refusal.to_string(), expected, "{mode:04o}");
            }
            let left: Vec<_> = std::fs::read_dir(&directory).unwrap().collect();
            assert!(left.is_empty(), "{mode:04o}");
        }
    }

    #[test]
    fn an_existing_directory_only_its_owner_can_enter_is_accepted() {
        for mode in [0o700, 0o500] {
            let base = tempfile::tempdir().unwrap();
            let store = existing_directory(base.path(), 0o700);
            std::fs::set_permissions(
                store.path().parent().unwrap(),
                std::fs::Permissions::from_mode(mode),
            )
            .unwrap();

            let found = store.find(SERVER).unwrap();

            assert_eq!(found, None, "{mode:04o}");
        }
    }

    #[test]
    fn a_directory_that_belongs_to_another_user_is_refused_and_leaves_nothing_in_it() {
        let base = tempfile::tempdir().unwrap();
        let store = existing_directory(base.path(), 0o700);
        let directory = store.path().parent().unwrap().to_owned();
        std::os::unix::fs::chown(&directory, Some(12_345), None)
            .expect("the tests run as root, as they do in the container, so that a directory can be given away");

        let refusal = store.put(SERVER, &credential("a", 1, None)).unwrap_err();

        assert_eq!(
            refusal.to_string(),
            format!(
                "the credentials directory `{}` is not owned by you: refusing to keep logins in it",
                directory.display()
            )
        );
        let left: Vec<_> = std::fs::read_dir(&directory).unwrap().collect();
        assert!(left.is_empty());
    }

    #[test]
    fn the_staged_file_has_a_name_nobody_can_guess() {
        let base = tempfile::tempdir().unwrap();
        let store = store_in(base.path());

        let first = store.stage(&Document::default()).unwrap();
        let second = store.stage(&Document::default()).unwrap();

        let names: Vec<String> = [&first, &second]
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_ne!(names[0], names[1]);
        for name in names {
            let middle = name
                .strip_prefix(".credentials.")
                .and_then(|rest| rest.strip_suffix(".tmp"))
                .unwrap_or_else(|| panic!("{name}"));
            assert_eq!(middle.len(), 32, "{name}");
            assert!(
                middle.bytes().all(|byte| byte.is_ascii_hexdigit()),
                "{name}"
            );
        }
    }
}
