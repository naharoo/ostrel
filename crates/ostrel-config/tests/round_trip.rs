//! A config serialises with the key names it is read with, so what a node serves as its effective config
//! parses back to the same config.

use std::path::{Path, PathBuf};

use ostrel_config::ClusterConfig;

fn repository_file(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn appendix_b_yaml() -> String {
    let markdown =
        std::fs::read_to_string(repository_file("../../docs/spec/b-example-config.md")).unwrap();
    markdown
        .split("```yaml\n")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .expect("Appendix B has a yaml block")
        .to_owned()
}

fn fixture_yaml(name: &str) -> String {
    std::fs::read_to_string(repository_file(&format!("tests/fixtures/{name}"))).unwrap()
}

fn assert_round_trips(yaml: &str) {
    let config = ClusterConfig::from_yaml(yaml).unwrap();
    let written = serde_json::to_string(&config).unwrap();
    let read_back = ClusterConfig::from_yaml(&written)
        .unwrap_or_else(|error| panic!("the serialised config does not parse: {error}\n{written}"));
    assert_eq!(read_back, config);
}

#[test]
fn appendix_b_round_trips() {
    assert_round_trips(&appendix_b_yaml());
}

#[test]
fn the_minimal_fixture_round_trips_with_every_default_applied() {
    assert_round_trips(&fixture_yaml("minimal.yaml"));
}
