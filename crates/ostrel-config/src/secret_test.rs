use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use serde::de::IgnoredAny;

use super::*;

#[derive(Default)]
struct FakeSecretSource {
    env: BTreeMap<String, OsString>,
    files: BTreeMap<PathBuf, Vec<u8>>,
}

impl FakeSecretSource {
    fn with_env(mut self, name: &str, value: &str) -> Self {
        self.env.insert(name.to_owned(), OsString::from(value));
        self
    }

    fn with_file(mut self, path: &str, contents: &[u8]) -> Self {
        self.files.insert(PathBuf::from(path), contents.to_vec());
        self
    }
}

impl SecretSource for FakeSecretSource {
    fn env_var(&self, name: &str) -> Option<OsString> {
        self.env.get(name).cloned()
    }

    fn read_file(&self, path: &Path) -> io::Result<Vec<u8>> {
        self.files
            .get(path)
            .cloned()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }
}

fn keys(inline: bool, env: Option<&str>, file: Option<&str>) -> SecretKeys {
    SecretKeys::new(
        inline.then_some(IgnoredAny),
        env.map(str::to_owned),
        file.map(PathBuf::from),
    )
}

#[test]
fn env_reference_alone_is_accepted() {
    assert_eq!(
        keys(false, Some("OSTREL_REDIS_URL"), None).required("url"),
        Ok(SecretRef::Env("OSTREL_REDIS_URL".to_owned()))
    );
}

#[test]
fn file_reference_alone_is_accepted() {
    assert_eq!(
        keys(false, None, Some("/run/secrets/url")).required("url"),
        Ok(SecretRef::File(PathBuf::from("/run/secrets/url")))
    );
}

#[test]
fn both_env_and_file_are_rejected() {
    assert_eq!(
        keys(false, Some("A"), Some("/a")).required("url"),
        Err(SecretReferenceError::BothSet { secret: "url" })
    );
}

#[test]
fn both_env_and_file_are_rejected_for_optional_secret() {
    assert_eq!(
        keys(false, Some("A"), Some("/a")).optional("password"),
        Err(SecretReferenceError::BothSet { secret: "password" })
    );
}

#[test]
fn missing_required_reference_is_rejected() {
    assert_eq!(
        keys(false, None, None).required("url"),
        Err(SecretReferenceError::Missing { secret: "url" })
    );
}

#[test]
fn missing_optional_reference_is_absent() {
    assert_eq!(keys(false, None, None).optional("password"), Ok(None));
}

#[test]
fn inline_secret_is_rejected_where_a_reference_is_expected() {
    assert_eq!(
        keys(true, None, None).required("url"),
        Err(SecretReferenceError::Inline { secret: "url" })
    );
}

#[test]
fn inline_secret_is_rejected_even_next_to_a_reference() {
    assert_eq!(
        keys(true, Some("A"), None).optional("password"),
        Err(SecretReferenceError::Inline { secret: "password" })
    );
}

#[test]
fn empty_env_name_is_rejected() {
    assert_eq!(
        keys(false, Some(""), None).required("url"),
        Err(SecretReferenceError::EmptyEnvName { secret: "url" })
    );
}

#[test]
fn empty_file_path_is_rejected() {
    assert_eq!(
        keys(false, None, Some("")).required("url"),
        Err(SecretReferenceError::EmptyFilePath { secret: "url" })
    );
}

#[test]
fn reference_error_messages_name_the_config_keys() {
    assert_eq!(
        SecretReferenceError::BothSet { secret: "url" }.to_string(),
        "set exactly one of `url_env` and `url_file`, not both"
    );
    assert_eq!(
        SecretReferenceError::Missing { secret: "url" }.to_string(),
        "one of `url_env` or `url_file` is required"
    );
    assert_eq!(
        SecretReferenceError::Inline { secret: "url" }.to_string(),
        "`url` must not hold a secret inline; reference it with `url_env` or `url_file`"
    );
}

#[test]
fn resolves_env_reference() {
    let source = FakeSecretSource::default().with_env("OSTREL_REDIS_URL", "redis://r:6379/0");
    let value = SecretRef::Env("OSTREL_REDIS_URL".to_owned())
        .resolve(&source)
        .unwrap();
    assert_eq!(value.expose(), b"redis://r:6379/0");
}

#[test]
fn resolves_file_reference_with_contents_unmodified() {
    let source = FakeSecretSource::default().with_file("/run/secrets/key", b"{\"keys\":[]}\n");
    let value = SecretRef::File(PathBuf::from("/run/secrets/key"))
        .resolve(&source)
        .unwrap();
    assert_eq!(value.expose(), b"{\"keys\":[]}\n");
}

#[test]
fn unset_env_variable_fails_resolution() {
    let error = SecretRef::Env("OSTREL_MISSING".to_owned())
        .resolve(&FakeSecretSource::default())
        .unwrap_err();
    assert_eq!(
        error,
        SecretResolutionError::EnvVarNotSet {
            var: "OSTREL_MISSING".to_owned()
        }
    );
}

#[test]
fn empty_env_variable_fails_resolution() {
    let source = FakeSecretSource::default().with_env("OSTREL_EMPTY", "");
    let error = SecretRef::Env("OSTREL_EMPTY".to_owned())
        .resolve(&source)
        .unwrap_err();
    assert_eq!(
        error,
        SecretResolutionError::EnvVarEmpty {
            var: "OSTREL_EMPTY".to_owned()
        }
    );
}

#[test]
fn missing_file_fails_resolution() {
    let error = SecretRef::File(PathBuf::from("/nope"))
        .resolve(&FakeSecretSource::default())
        .unwrap_err();
    assert!(
        matches!(&error, SecretResolutionError::FileUnreadable { path, source }
            if path == Path::new("/nope") && source.kind() == io::ErrorKind::NotFound),
        "{error:?}"
    );
}

#[test]
fn empty_file_fails_resolution() {
    let source = FakeSecretSource::default().with_file("/run/secrets/empty", b"");
    let error = SecretRef::File(PathBuf::from("/run/secrets/empty"))
        .resolve(&source)
        .unwrap_err();
    assert_eq!(
        error,
        SecretResolutionError::FileEmpty {
            path: PathBuf::from("/run/secrets/empty")
        }
    );
}

#[test]
fn secret_value_debug_is_redacted() {
    let source = FakeSecretSource::default().with_env("OSTREL_COOKIE_KEY", "hunter2");
    let value = SecretRef::Env("OSTREL_COOKIE_KEY".to_owned())
        .resolve(&source)
        .unwrap();
    let debug = format!("{value:?}");
    assert_eq!(debug, "SecretValue(<redacted>)");
}

#[test]
fn secret_value_exposes_utf8_text() {
    let source = FakeSecretSource::default().with_env("OSTREL_REDIS_URL", "redis://r");
    let value = SecretRef::Env("OSTREL_REDIS_URL".to_owned())
        .resolve(&source)
        .unwrap();
    assert_eq!(value.expose_str(), Ok("redis://r"));
}

#[test]
fn secret_value_rejects_non_utf8_text() {
    let source = FakeSecretSource::default().with_file("/bin", &[0xff, 0xfe]);
    let value = SecretRef::File(PathBuf::from("/bin"))
        .resolve(&source)
        .unwrap();
    assert!(value.expose_str().is_err());
}

#[test]
fn process_source_reads_environment_set_by_the_test_runner() {
    assert!(ProcessSecretSource.env_var("CARGO_MANIFEST_DIR").is_some());
}

#[test]
fn process_source_reports_unset_environment_variable() {
    assert_eq!(
        ProcessSecretSource.env_var("OSTREL_CONFIG_TEST_VARIABLE_THAT_IS_NEVER_SET"),
        None
    );
}

#[test]
fn process_source_reads_files() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let contents = ProcessSecretSource.read_file(&manifest).unwrap();
    assert!(contents.starts_with(b"[package]"));
}

#[test]
fn process_source_reports_missing_file() {
    let error = ProcessSecretSource
        .read_file(Path::new("/nonexistent/ostrel/secret"))
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
}
