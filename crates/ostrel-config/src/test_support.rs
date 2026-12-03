use crate::{ClusterConfig, ParseError};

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
