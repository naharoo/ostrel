use super::*;

use std::ffi::OsString;

use ostrel_config::SecretSource;

fn source_of<'a>(
    env: &'a dyn Fn(&str) -> Option<OsString>,
    read_file: &'a dyn Fn(&std::path::Path) -> std::io::Result<Vec<u8>>,
) -> SecretSource<'a> {
    SecretSource {
        env_var: env,
        read_file,
    }
}

fn no_files(_: &std::path::Path) -> std::io::Result<Vec<u8>> {
    Err(std::io::Error::other("no files"))
}

fn token_with(env: &dyn Fn(&str) -> Option<OsString>) -> Option<Token> {
    EnvironmentToken::new(&source_of(env, &no_files))
        .token()
        .expect("the environment holds no credentials to refuse")
}

#[test]
fn the_token_is_what_the_environment_variable_holds() {
    let token = token_with(&|name| (name == "OSTREL_TOKEN").then(|| OsString::from("abc.def")));

    assert_eq!(token.as_ref().map(Token::bearer), Some("abc.def"));
}

#[test]
fn the_variable_is_named_ostrel_token() {
    assert_eq!(TOKEN_VAR, "OSTREL_TOKEN");
    assert_eq!(SERVER_VAR, "OSTREL_CONTROL_URL");
}

#[test]
fn a_token_held_under_the_old_name_is_not_read() {
    let token = token_with(&|name| (name == "OSTREL_CONTROL_TOKEN").then(|| OsString::from("old")));

    assert!(token.is_none());
}

#[test]
fn no_variable_is_no_token() {
    assert!(token_with(&|_| None).is_none());
}

#[test]
fn an_empty_variable_is_no_token() {
    assert!(token_with(&|_| Some(OsString::new())).is_none());
}

#[cfg(unix)]
#[test]
fn a_variable_that_is_not_text_is_no_token() {
    use std::os::unix::ffi::OsStringExt as _;

    assert!(token_with(&|_| Some(OsString::from_vec(vec![0xff, 0xfe]))).is_none());
}

#[test]
fn a_token_is_never_printed_by_debug() {
    let token = token_with(&|_| Some(OsString::from("super-secret-value"))).expect("a token");

    assert_eq!(format!("{token:?}"), "Token(<redacted>)");
    assert_eq!(format!("{token:#?}"), "Token(<redacted>)");
}

mod cached {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;

    use super::*;
    use crate::credentials::{Credential, CredentialError, CredentialStore};
    use crate::token::{CachedToken, Origin, TokenChain};

    const SERVER: &str = "https://ostrel.acme.com";
    const EXPIRES: i64 = 1_800_000_000;

    fn cache_in(directory: &Path) -> impl Fn(&str) -> Option<OsString> {
        let home = directory.as_os_str().to_owned();
        move |name| (name == "XDG_CONFIG_HOME").then(|| home.clone())
    }

    fn put(directory: &Path, access: &str) -> CredentialStore {
        let store = CredentialStore::in_environment(&cache_in(directory)).unwrap();
        store
            .put(
                SERVER,
                &Credential {
                    access: Token::new(access.to_owned()),
                    expires_at_unix: Some(EXPIRES),
                    issuer: "https://idp.example".to_owned(),
                    refresh: None,
                },
            )
            .unwrap();
        store
    }

    fn cached(directory: &Path, now: i64) -> Result<Option<Token>, CredentialError> {
        let env = cache_in(directory);
        CachedToken::new(&source_of(&env, &no_files), SERVER, now).token()
    }

    #[test]
    fn a_login_that_has_not_expired_is_the_token() {
        let directory = tempfile::tempdir().unwrap();
        put(directory.path(), "cached-token");

        let token = cached(directory.path(), EXPIRES - 31).unwrap();

        assert_eq!(token.as_ref().map(Token::bearer), Some("cached-token"));
    }

    #[test]
    fn a_login_is_expired_thirty_seconds_before_the_second_it_names() {
        let directory = tempfile::tempdir().unwrap();
        put(directory.path(), "cached-token");

        let refusal = cached(directory.path(), EXPIRES - 30).unwrap_err();

        assert_eq!(
            refusal.to_string(),
            "the login to `https://ostrel.acme.com` has expired: run `ostrel ctl login`"
        );
    }

    #[test]
    fn a_login_that_names_no_expiry_is_never_expired() {
        let directory = tempfile::tempdir().unwrap();
        CredentialStore::in_environment(&cache_in(directory.path()))
            .unwrap()
            .put(
                SERVER,
                &Credential {
                    access: Token::new("cached-token".to_owned()),
                    expires_at_unix: None,
                    issuer: "https://idp.example".to_owned(),
                    refresh: None,
                },
            )
            .unwrap();

        let token = cached(directory.path(), i64::MAX).unwrap();

        assert_eq!(token.as_ref().map(Token::bearer), Some("cached-token"));
    }

    #[test]
    fn a_login_is_expired_at_the_second_it_names() {
        let directory = tempfile::tempdir().unwrap();
        put(directory.path(), "cached-token");

        let refusal = cached(directory.path(), EXPIRES).unwrap_err();

        assert_eq!(
            refusal.to_string(),
            "the login to `https://ostrel.acme.com` has expired: run `ostrel ctl login`"
        );
    }

    #[test]
    fn a_machine_with_no_home_has_no_cache_to_read() {
        let secrets = source_of(&|_| None, &no_files);

        let token = CachedToken::new(&secrets, SERVER, 0).token().unwrap();

        assert!(token.is_none());
    }

    #[test]
    fn a_server_with_no_login_has_no_cached_token() {
        let directory = tempfile::tempdir().unwrap();

        assert!(cached(directory.path(), 0).unwrap().is_none());
    }

    #[test]
    fn the_login_of_another_server_is_not_this_servers() {
        let directory = tempfile::tempdir().unwrap();
        put(directory.path(), "cached-token");
        let env = cache_in(directory.path());

        let token = CachedToken::new(&source_of(&env, &no_files), "http://elsewhere", 0)
            .token()
            .unwrap();

        assert!(token.is_none());
    }

    #[test]
    fn a_cache_others_can_read_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        let store = put(directory.path(), "cached-token");
        std::fs::set_permissions(store.path(), std::fs::Permissions::from_mode(0o644)).unwrap();

        let refusal = cached(directory.path(), 0).unwrap_err();

        assert!(matches!(
            refusal,
            CredentialError::TooWide { mode: 0o644, .. }
        ));
    }

    fn chain_in(
        directory: &Path,
        environment_token: Option<&'static str>,
    ) -> Result<Option<(String, Origin)>, CredentialError> {
        let home = directory.as_os_str().to_owned();
        let env = move |name: &str| match name {
            "XDG_CONFIG_HOME" => Some(home.clone()),
            "OSTREL_TOKEN" => environment_token.map(OsString::from),
            _ => None,
        };
        let secrets = source_of(&env, &no_files);
        TokenChain::new(&secrets, SERVER, 0)
            .found()
            .map(|found| found.map(|found| (found.token.bearer().to_owned(), found.origin)))
    }

    #[test]
    fn the_environment_wins_over_the_cache() {
        let directory = tempfile::tempdir().unwrap();
        put(directory.path(), "cached-token");

        let found = chain_in(directory.path(), Some("env-token")).unwrap();

        assert_eq!(found, Some(("env-token".to_owned(), Origin::Environment)));
    }

    #[test]
    fn the_environment_is_enough_without_a_cache_to_read() {
        let directory = tempfile::tempdir().unwrap();
        let store = put(directory.path(), "cached-token");
        std::fs::set_permissions(store.path(), std::fs::Permissions::from_mode(0o644)).unwrap();

        let found = chain_in(directory.path(), Some("env-token")).unwrap();

        assert_eq!(found, Some(("env-token".to_owned(), Origin::Environment)));
    }

    #[test]
    fn without_the_environment_the_cache_is_the_token() {
        let directory = tempfile::tempdir().unwrap();
        put(directory.path(), "cached-token");

        let found = chain_in(directory.path(), None).unwrap();

        assert_eq!(found, Some(("cached-token".to_owned(), Origin::Cache)));
    }

    #[test]
    fn an_empty_environment_variable_falls_through_to_the_cache() {
        let directory = tempfile::tempdir().unwrap();
        put(directory.path(), "cached-token");

        let found = chain_in(directory.path(), Some("")).unwrap();

        assert_eq!(found, Some(("cached-token".to_owned(), Origin::Cache)));
    }

    #[test]
    fn neither_is_no_token() {
        let directory = tempfile::tempdir().unwrap();

        assert_eq!(chain_in(directory.path(), None).unwrap(), None);
    }
}
