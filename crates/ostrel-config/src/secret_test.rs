use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use serde::de::IgnoredAny;

use super::*;

#[derive(Default)]
struct FakeSecrets {
    env: BTreeMap<String, OsString>,
    files: BTreeMap<PathBuf, Vec<u8>>,
}

impl FakeSecrets {
    fn with_env(mut self, name: &str, value: &str) -> Self {
        self.env.insert(name.to_owned(), OsString::from(value));
        self
    }

    #[cfg(unix)]
    fn with_env_bytes(mut self, name: &str, value: &[u8]) -> Self {
        use std::os::unix::ffi::OsStringExt as _;
        self.env
            .insert(name.to_owned(), OsString::from_vec(value.to_vec()));
        self
    }

    fn with_file(mut self, path: &str, contents: &[u8]) -> Self {
        self.files.insert(PathBuf::from(path), contents.to_vec());
        self
    }

    fn resolve(&self, reference: &SecretRef) -> Result<SecretValue, SecretResolutionError> {
        let env_var = |name: &str| self.env.get(name).cloned();
        let read_file = |path: &Path| {
            self.files
                .get(path)
                .cloned()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        };
        reference.resolve(&SecretSource {
            env_var: &env_var,
            read_file: &read_file,
        })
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
    let secrets = FakeSecrets::default().with_env("OSTREL_REDIS_URL", "redis://r:6379/0");
    let value = secrets
        .resolve(&SecretRef::Env("OSTREL_REDIS_URL".to_owned()))
        .unwrap();
    assert_eq!(value.expose(), b"redis://r:6379/0");
}

#[test]
fn resolves_file_reference_with_contents_unmodified() {
    let secrets = FakeSecrets::default().with_file("/run/secrets/key", b"{\"keys\":[]}\n");
    let value = secrets
        .resolve(&SecretRef::File(PathBuf::from("/run/secrets/key")))
        .unwrap();
    assert_eq!(value.expose(), b"{\"keys\":[]}\n");
}

#[test]
fn unset_env_variable_fails_resolution() {
    let error = FakeSecrets::default()
        .resolve(&SecretRef::Env("OSTREL_MISSING".to_owned()))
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
    let error = FakeSecrets::default()
        .with_env("OSTREL_EMPTY", "")
        .resolve(&SecretRef::Env("OSTREL_EMPTY".to_owned()))
        .unwrap_err();
    assert_eq!(
        error,
        SecretResolutionError::EnvVarEmpty {
            var: "OSTREL_EMPTY".to_owned()
        }
    );
}

#[cfg(unix)]
#[test]
fn non_utf8_env_variable_fails_resolution() {
    let error = FakeSecrets::default()
        .with_env_bytes("OSTREL_BINARY", &[0xff, 0xfe])
        .resolve(&SecretRef::Env("OSTREL_BINARY".to_owned()))
        .unwrap_err();
    assert_eq!(
        error,
        SecretResolutionError::EnvVarNotUnicode {
            var: "OSTREL_BINARY".to_owned()
        }
    );
}

#[test]
fn missing_file_fails_resolution() {
    let error = FakeSecrets::default()
        .resolve(&SecretRef::File(PathBuf::from("/nope")))
        .unwrap_err();
    assert_eq!(
        error,
        SecretResolutionError::FileUnreadable {
            path: PathBuf::from("/nope"),
            source: io::Error::from(io::ErrorKind::NotFound),
        }
    );
}

#[test]
fn empty_file_fails_resolution() {
    let error = FakeSecrets::default()
        .with_file("/run/secrets/empty", b"")
        .resolve(&SecretRef::File(PathBuf::from("/run/secrets/empty")))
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
    let value = FakeSecrets::default()
        .with_env("OSTREL_COOKIE_KEY", "hunter2")
        .resolve(&SecretRef::Env("OSTREL_COOKIE_KEY".to_owned()))
        .unwrap();
    let debug = format!("{value:?}");
    assert_eq!(debug, "SecretValue(<redacted>)");
}

#[test]
fn secret_value_exposes_utf8_text() {
    let value = FakeSecrets::default()
        .with_env("OSTREL_REDIS_URL", "redis://r")
        .resolve(&SecretRef::Env("OSTREL_REDIS_URL".to_owned()))
        .unwrap();
    assert_eq!(value.expose_str(), Ok("redis://r"));
}

#[test]
fn secret_value_rejects_non_utf8_text() {
    let value = FakeSecrets::default()
        .with_file("/bin", &[0xff, 0xfe])
        .resolve(&SecretRef::File(PathBuf::from("/bin")))
        .unwrap();
    let error = value.expose_str().unwrap_err();
    assert_eq!((error.valid_up_to(), error.error_len()), (0, Some(1)));
}

#[test]
fn process_source_reads_environment_set_by_the_test_runner() {
    let value = SecretRef::Env("CARGO_MANIFEST_DIR".to_owned())
        .resolve(&SecretSource::PROCESS)
        .unwrap();
    assert_eq!(value.expose(), env!("CARGO_MANIFEST_DIR").as_bytes());
}

#[test]
fn process_source_reports_unset_environment_variable() {
    let error = SecretRef::Env("OSTREL_CONFIG_TEST_VARIABLE_THAT_IS_NEVER_SET".to_owned())
        .resolve(&SecretSource::PROCESS)
        .unwrap_err();
    assert_eq!(
        error,
        SecretResolutionError::EnvVarNotSet {
            var: "OSTREL_CONFIG_TEST_VARIABLE_THAT_IS_NEVER_SET".to_owned()
        }
    );
}

#[test]
fn process_source_reads_files() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let value = SecretRef::File(manifest.clone())
        .resolve(&SecretSource::PROCESS)
        .unwrap();
    assert_eq!(value.expose(), std::fs::read(manifest).unwrap());
}

#[test]
fn process_source_reports_missing_file() {
    let error = SecretRef::File(PathBuf::from("/nonexistent/ostrel/secret"))
        .resolve(&SecretSource::PROCESS)
        .unwrap_err();
    assert_eq!(
        error,
        SecretResolutionError::FileUnreadable {
            path: PathBuf::from("/nonexistent/ostrel/secret"),
            source: io::Error::from(io::ErrorKind::NotFound),
        }
    );
}

#[test]
fn resolution_errors_are_equal_only_to_the_same_variant_and_fields() {
    let env = |var: &str| SecretResolutionError::EnvVarNotSet {
        var: var.to_owned(),
    };
    let unreadable = |kind| SecretResolutionError::FileUnreadable {
        path: PathBuf::from("/a"),
        source: io::Error::from(kind),
    };
    assert_eq!(env("A"), env("A"));
    assert_ne!(env("A"), env("B"));
    assert_ne!(
        env("A"),
        SecretResolutionError::EnvVarEmpty {
            var: "A".to_owned()
        }
    );
    assert_ne!(
        SecretResolutionError::EnvVarNotUnicode {
            var: "A".to_owned()
        },
        SecretResolutionError::EnvVarEmpty {
            var: "A".to_owned()
        }
    );
    assert_eq!(
        unreadable(io::ErrorKind::NotFound),
        unreadable(io::ErrorKind::NotFound)
    );
    assert_ne!(
        unreadable(io::ErrorKind::NotFound),
        unreadable(io::ErrorKind::PermissionDenied)
    );
    assert_ne!(
        unreadable(io::ErrorKind::NotFound),
        SecretResolutionError::FileEmpty {
            path: PathBuf::from("/a")
        }
    );
    assert_ne!(
        SecretResolutionError::FileEmpty {
            path: PathBuf::from("/a")
        },
        SecretResolutionError::FileEmpty {
            path: PathBuf::from("/b")
        }
    );
}
