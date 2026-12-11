use crate::{ClusterConfig, ParseError, ViolationKind};

pub(crate) const MINIMAL_CONFIG: &str = "\
cluster:
  name: test
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 0.0.0.0:7700
";

/// A config with no structural violations; tests change one thing in it.
pub(crate) fn valid_config() -> ClusterConfig {
    parse_with(
        "control:\n  public_url: https://ostrel.example.com\nauth:\n  client:\n    issuer: https://ostrel.example.com\n    signing_keys_env: OSTREL_SIGNING_KEYS\n",
    )
    .expect("valid config must parse")
}

/// The violations of `config` as `(key, kind)` pairs, in reporting order; empty when it is valid.
pub(crate) fn violations(config: &ClusterConfig) -> Vec<(String, ViolationKind)> {
    match config.validate() {
        Ok(()) => Vec::new(),
        Err(violations) => violations
            .violations()
            .iter()
            .map(|violation| (violation.key().to_owned(), violation.kind().clone()))
            .collect(),
    }
}

pub(crate) fn violation(key: &str, kind: ViolationKind) -> Vec<(String, ViolationKind)> {
    vec![(key.to_owned(), kind)]
}

pub(crate) fn parse_with(extra_sections: &str) -> Result<ClusterConfig, ParseError> {
    ClusterConfig::from_yaml(&format!("{MINIMAL_CONFIG}{extra_sections}"))
}

pub(crate) fn parse_section<T: serde::de::DeserializeOwned>(yaml: &str) -> T {
    crate::yaml::from_yaml_str(yaml).unwrap_or_else(|error| panic!("section must parse: {error}"))
}

pub(crate) fn section_error<T: serde::de::DeserializeOwned + std::fmt::Debug>(
    yaml: &str,
) -> ParseError {
    crate::yaml::from_yaml_str::<T>(yaml).expect_err("section must be rejected")
}

/// Asserts that `all` holds exactly the values named `expected`, in order, and that each value displays
/// as its name and deserializes from it.
pub(crate) fn assert_named<T>(all: &[T], name: fn(T) -> &'static str, expected: &[&str])
where
    T: serde::de::DeserializeOwned + Copy + PartialEq + std::fmt::Debug + std::fmt::Display,
{
    let names: Vec<&str> = all.iter().map(|value| name(*value)).collect();
    assert_eq!(names, expected);
    for value in all {
        assert_eq!(value.to_string(), name(*value));
        assert_eq!(crate::yaml::from_yaml_str::<T>(name(*value)), Ok(*value));
    }
}
