//! The operations guide cites only what the node has: the metrics it exposes and the config keys it reads, and
//! the guide's index links it.

use ostrel_config::{CanonicalConfig, ClusterConfig};
use ostrel_e2e::guide_check::{
    cited_keys, config_paths, metric_names, unknown_keys, unknown_metrics,
};

use crate::spec_metrics::{EXPECTED, KMS};
use crate::support::Test;

const GUIDE: &str = include_str!("../../../../docs/guide/operations.md");
const INDEX: &str = include_str!("../../../../docs/guide/README.md");
const APPENDIX_B: &str = include_str!("../../../../docs/spec/b-example-config.md");

fn effective_config_of_the_example() -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let yaml = APPENDIX_B
        .split("```yaml\n")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .ok_or("the example config has no yaml block")?;
    let canonical = CanonicalConfig::of(&ClusterConfig::from_yaml(yaml)?)?;
    Ok(serde_json::from_slice(canonical.bytes())?)
}

#[test]
fn the_guide_cites_the_metrics_of_the_specification_and_cites_some() -> Test {
    let known: Vec<&str> = EXPECTED
        .iter()
        .map(|(name, _, _)| *name)
        .chain([KMS])
        .collect();

    assert_eq!(unknown_metrics(GUIDE, &known), Vec::<String>::new());
    assert!(metric_names(GUIDE).len() >= 10, "{:?}", metric_names(GUIDE));
    Ok(())
}

#[test]
fn the_guide_cites_only_config_keys_the_example_config_has() -> Test {
    let paths = config_paths(&effective_config_of_the_example()?);

    assert_eq!(unknown_keys(GUIDE, &paths), Vec::<String>::new());
    assert!(cited_keys(GUIDE).len() >= 10, "{:?}", cited_keys(GUIDE));
    Ok(())
}

#[test]
fn the_index_of_the_guide_links_the_operations_page() {
    assert!(INDEX.contains("](operations.md)"), "{INDEX}");
}
