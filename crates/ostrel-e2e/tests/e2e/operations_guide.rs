//! The operations guide cites only what the node has: the metrics it exposes and the config keys it reads, and
//! the guide's index links it.

use ostrel_config::{CanonicalConfig, ClusterConfig};
use ostrel_e2e::guide_check::{
    alert_expressions, cited_keys, cited_labels, config_paths, metric_names, unknown_keys,
    unknown_metrics,
};

use crate::spec_metrics::{EXPECTED, KMS};
use crate::support::Test;

const GUIDE: &str = include_str!("../../../../docs/guide/operations.md");
const UI_GUIDE: &str = include_str!("../../../../docs/guide/ui.md");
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
fn the_guide_cites_the_metrics_of_the_specification_and_cites_some() {
    let known: Vec<&str> = EXPECTED
        .iter()
        .map(|(name, _, _)| *name)
        .chain([KMS])
        .collect();

    assert_eq!(unknown_metrics(GUIDE, &known), Vec::<String>::new());
    assert!(metric_names(GUIDE).len() >= 10, "{:?}", metric_names(GUIDE));
}

#[test]
fn the_guide_cites_only_config_keys_the_example_config_has() -> Test {
    let paths = config_paths(&effective_config_of_the_example()?);

    assert_eq!(unknown_keys(GUIDE, &paths), Vec::<String>::new());
    assert!(cited_keys(GUIDE).len() >= 10, "{:?}", cited_keys(GUIDE));
    Ok(())
}

#[test]
fn the_ui_page_of_the_guide_cites_only_keys_the_effective_config_has_and_links_from_the_index()
-> Result<(), Box<dyn std::error::Error>> {
    let paths = config_paths(&effective_config_of_the_example()?);

    assert_eq!(unknown_keys(UI_GUIDE, &paths), Vec::<String>::new());
    assert!(
        cited_keys(UI_GUIDE).len() >= 6,
        "{:?}",
        cited_keys(UI_GUIDE)
    );
    assert!(INDEX.contains("](ui.md)"), "{INDEX}");
    Ok(())
}

#[test]
fn the_index_of_the_guide_links_the_operations_page() {
    assert!(INDEX.contains("](operations.md)"), "{INDEX}");
}

#[test]
fn an_alert_of_the_guide_selects_and_groups_only_by_labels_its_metrics_have() {
    let expressions = alert_expressions(GUIDE, "What to alert on");

    assert!(expressions.len() >= 8, "{expressions:?}");
    let mut unknown = Vec::new();
    for expression in &expressions {
        let have: Vec<&str> = metric_names(expression)
            .iter()
            .filter_map(|name| EXPECTED.iter().find(|(known, _, _)| known == name))
            .flat_map(|(_, _, labels)| labels.iter().copied())
            .chain(["le"])
            .collect();
        for label in cited_labels(expression) {
            if !have.contains(&label.as_str()) {
                unknown.push(format!("{label} in {expression}"));
            }
        }
    }
    assert_eq!(unknown, Vec::<String>::new());
}
