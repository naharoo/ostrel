use std::io;
use std::path::{Path, PathBuf};

use super::*;
use crate::{BackendKind, ConfigViolations};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[test]
fn loads_a_valid_config_file_with_defaults_applied() {
    let config = load_cluster_config(&fixture("minimal.yaml")).unwrap();
    assert_eq!(config.cluster.name, "fixture");
    assert_eq!(config.backend.kind, BackendKind::Memory);
    assert_eq!(config.backend.redis, None);
}

#[test]
fn reports_a_missing_file_with_its_path() {
    let path = Path::new("/nonexistent/ostrel/ostrel.yaml");
    let error = load_cluster_config(path).unwrap_err();
    assert_eq!(
        error,
        LoadError::Read {
            path: path.to_owned(),
            source: io::Error::from(io::ErrorKind::NotFound),
        }
    );
    assert_eq!(
        error.to_string(),
        "cannot read config file `/nonexistent/ostrel/ostrel.yaml`"
    );
}

#[test]
fn reports_a_file_that_is_not_utf8_as_unreadable() {
    let path = fixture("not-utf8.yaml");
    let error = load_cluster_config(&path).unwrap_err();
    assert_eq!(
        error,
        LoadError::Read {
            path,
            source: io::Error::from(io::ErrorKind::InvalidData),
        }
    );
}

#[test]
fn reports_a_schema_error_with_its_path_and_location() {
    let path = fixture("unknown-key.yaml");
    let error = load_cluster_config(&path).unwrap_err();
    let expected_source = ClusterConfig::from_yaml(&std::fs::read_to_string(&path).unwrap())
        .expect_err("fixture has an unknown key");
    assert_eq!(
        error,
        LoadError::Invalid {
            path: path.clone(),
            source: expected_source,
        }
    );
    assert_eq!(
        error.to_string(),
        format!(
            "invalid config file `{}`: line 4, column 3: unknown field `knd`, expected one of kind, redis, postgres",
            path.display()
        )
    );
}

#[test]
fn reports_every_structural_violation_with_its_path() {
    let path = fixture("structural-violations.yaml");
    let error = load_cluster_config(&path).unwrap_err();
    let violations = ClusterConfig::from_yaml(&std::fs::read_to_string(&path).unwrap())
        .unwrap()
        .validate()
        .unwrap_err();
    assert_eq!(
        error,
        LoadError::Violations {
            path: path.clone(),
            violations: violations.clone(),
        }
    );
    assert_eq!(
        violations.to_string(),
        "2 structural violations in the cluster config:\n\
         \x20 `backend.redis`: required when `backend.kind` is redis\n\
         \x20 `listeners`: must not be empty"
    );
    assert_eq!(
        error.to_string(),
        format!(
            "config file `{}` breaks structural rules: {violations}",
            path.display()
        )
    );
}

#[test]
fn load_errors_are_equal_only_to_the_same_variant_and_fields() {
    let read = |kind| LoadError::Read {
        path: PathBuf::from("/a"),
        source: io::Error::from(kind),
    };
    let violations = || -> ConfigViolations {
        let mut config = crate::test_support::valid_config();
        config.cluster.name = String::new();
        config.validate().unwrap_err()
    };
    let invalid = || LoadError::Invalid {
        path: PathBuf::from("/a"),
        source: crate::yaml::from_yaml_str::<u32>("x").unwrap_err(),
    };
    assert_eq!(read(io::ErrorKind::NotFound), read(io::ErrorKind::NotFound));
    assert_ne!(
        read(io::ErrorKind::NotFound),
        read(io::ErrorKind::PermissionDenied)
    );
    assert_eq!(invalid(), invalid());
    assert_ne!(read(io::ErrorKind::NotFound), invalid());
    assert_eq!(
        LoadError::Violations {
            path: PathBuf::from("/a"),
            violations: violations(),
        },
        LoadError::Violations {
            path: PathBuf::from("/a"),
            violations: violations(),
        }
    );
    assert_ne!(
        invalid(),
        LoadError::Violations {
            path: PathBuf::from("/a"),
            violations: violations(),
        }
    );
    assert_ne!(
        LoadError::Violations {
            path: PathBuf::from("/a"),
            violations: violations(),
        },
        read(io::ErrorKind::NotFound)
    );
}
