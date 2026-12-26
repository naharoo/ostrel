//! A config serialises with the key names it is read with, so what a node serves as its effective config
//! parses back to the same config.

use std::error::Error;
use std::path::{Path, PathBuf};

use ostrel_config::ClusterConfig;

fn repository_file(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn appendix_b_yaml() -> Result<String, Box<dyn Error>> {
    let markdown = std::fs::read_to_string(repository_file("../../docs/spec/b-example-config.md"))?;
    let yaml = markdown
        .split("```yaml\n")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .ok_or("Appendix B has no yaml block")?;
    Ok(yaml.to_owned())
}

fn fixture_yaml(name: &str) -> Result<String, Box<dyn Error>> {
    Ok(std::fs::read_to_string(repository_file(&format!(
        "tests/fixtures/{name}"
    )))?)
}

fn assert_round_trips(yaml: &str) -> Result<(), Box<dyn Error>> {
    let config = ClusterConfig::from_yaml(yaml)?;
    let written = serde_json::to_string(&config)?;
    let read_back = ClusterConfig::from_yaml(&written)
        .map_err(|error| format!("the serialised config does not parse: {error}\n{written}"))?;
    assert_eq!(read_back, config);
    Ok(())
}

#[test]
fn appendix_b_round_trips() -> Result<(), Box<dyn Error>> {
    assert_round_trips(&appendix_b_yaml()?)
}

#[test]
fn the_minimal_fixture_round_trips_with_every_default_applied() -> Result<(), Box<dyn Error>> {
    assert_round_trips(&fixture_yaml("minimal.yaml")?)
}

#[test]
fn a_config_that_sets_every_secret_bearing_and_optional_key_renders_to_itself_after_it_is_read_back()
-> Result<(), Box<dyn Error>> {
    let config = ClusterConfig::from_yaml(&fixture_yaml("optional-sections.yaml")?)?;
    let written = serde_json::to_string(&config)?;

    let read_back = ClusterConfig::from_yaml(&written)
        .map_err(|error| format!("the serialised config does not parse: {error}\n{written}"))?;

    assert_eq!(serde_json::to_string(&read_back)?, written);
    Ok(())
}

#[test]
fn a_postgres_config_with_explicit_connections_round_trips() -> Result<(), Box<dyn Error>> {
    assert_round_trips(&fixture_yaml("postgres-sections.yaml")?)
}

#[test]
fn a_postgres_config_without_connections_round_trips() -> Result<(), Box<dyn Error>> {
    assert_round_trips(&fixture_yaml("postgres-default-connections.yaml")?)
}

#[test]
fn a_postgres_config_renders_to_itself_after_it_is_read_back() -> Result<(), Box<dyn Error>> {
    for name in [
        "postgres-sections.yaml",
        "postgres-default-connections.yaml",
    ] {
        let config = ClusterConfig::from_yaml(&fixture_yaml(name)?)?;
        let written = serde_json::to_string(&config)?;

        let read_back = ClusterConfig::from_yaml(&written).map_err(|error| {
            format!("{name}: the serialised config does not parse: {error}\n{written}")
        })?;

        assert_eq!(serde_json::to_string(&read_back)?, written, "{name}");
    }
    Ok(())
}

#[test]
fn the_served_config_of_a_default_notifications_postgres_shows_the_listen_connections()
-> Result<(), Box<dyn Error>> {
    let config = ClusterConfig::from_yaml(&fixture_yaml("postgres-default-connections.yaml")?)?;
    let written: serde_json::Value = serde_json::to_value(&config)?;
    assert_eq!(
        written["backend"]["postgres"]["notifications"],
        serde_json::json!({ "enabled": true, "url_env": "OSTREL_POSTGRES_LISTEN_URL", "connections": 1 })
    );
    Ok(())
}
