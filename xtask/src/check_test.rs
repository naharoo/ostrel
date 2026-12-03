use serde_json::{Value, json};

use super::*;

const RULES: &str = r#"
[layers.domain]
description = "Gateway logic"
forbidden_external = ["tonic", "tower*"]

[layers.adapter]
description = "Storage technologies"

[layers.test-support]
description = "Test utilities"

[crates.ostrel-backend]
layer = "domain"

[crates.ostrel-core]
layer = "domain"
may_depend_on = ["ostrel-backend"]
allowed_external_exceptions = ["tower-service"]

[crates.ostrel-backend-memory]
layer = "adapter"
may_depend_on = ["ostrel-backend"]
dev_may_depend_on = ["ostrel-testkit"]
forbidden_external = ["redis"]

[crates.ostrel-testkit]
layer = "test-support"
may_depend_on = ["ostrel-backend", "ostrel-backend-memory"]
"#;

const PACKAGES: [&str; 4] = [
    "ostrel-backend",
    "ostrel-backend-memory",
    "ostrel-core",
    "ostrel-testkit",
];

struct Edge {
    from: &'static str,
    to: &'static str,
    kind: Value,
}

fn normal(from: &'static str, to: &'static str) -> Edge {
    Edge {
        from,
        to,
        kind: Value::Null,
    }
}

fn build(from: &'static str, to: &'static str) -> Edge {
    Edge {
        from,
        to,
        kind: json!("build"),
    }
}

fn dev(from: &'static str, to: &'static str) -> Edge {
    Edge {
        from,
        to,
        kind: json!("dev"),
    }
}

fn workspace(packages: &[&str], edges: &[Edge]) -> Workspace {
    let packages: Vec<Value> = packages
        .iter()
        .map(|package| {
            let dependencies: Vec<Value> = edges
                .iter()
                .filter(|edge| edge.from == *package)
                .map(|edge| json!({ "name": edge.to, "kind": edge.kind }))
                .collect();
            json!({ "name": package, "dependencies": dependencies })
        })
        .collect();
    let metadata = json!({ "workspace_root": "/repo", "packages": packages });
    Workspace::from_metadata_json(&metadata.to_string()).unwrap()
}

fn run(edges: &[Edge]) -> Report {
    run_with(&PACKAGES, edges)
}

fn run_with(packages: &[&str], edges: &[Edge]) -> Report {
    check(&Rules::parse(RULES).unwrap(), &workspace(packages, edges))
}

fn name(text: &str) -> CrateName {
    CrateName::from(text)
}

fn forbidden_internal(from: &str, to: &str, kind: DependencyKind) -> Violation {
    Violation::ForbiddenInternal {
        from: name(from),
        to: name(to),
        kind,
    }
}

fn forbidden_external(from: &str, to: &str, kind: DependencyKind, glob: &str) -> Violation {
    Violation::ForbiddenExternal {
        from: name(from),
        to: name(to),
        kind,
        glob: Glob::from(glob),
    }
}

#[test]
fn allowed_internal_edges_pass() {
    let report = run(&[
        normal("ostrel-core", "ostrel-backend"),
        build("ostrel-testkit", "ostrel-backend-memory"),
    ]);

    assert!(report.is_ok(), "{report}");
}

#[test]
fn internal_normal_edge_outside_may_depend_on_fails() {
    let report = run(&[normal("ostrel-core", "ostrel-backend-memory")]);

    assert_eq!(
        report.violations,
        [forbidden_internal(
            "ostrel-core",
            "ostrel-backend-memory",
            DependencyKind::Normal
        )]
    );
}

#[test]
fn internal_build_edge_is_checked_against_may_depend_on() {
    let report = run(&[build("ostrel-core", "ostrel-testkit")]);

    assert_eq!(
        report.violations,
        [forbidden_internal(
            "ostrel-core",
            "ostrel-testkit",
            DependencyKind::Build
        )]
    );
}

#[test]
fn dev_edge_is_allowed_by_dev_may_depend_on() {
    let report = run(&[dev("ostrel-backend-memory", "ostrel-testkit")]);

    assert!(report.is_ok(), "{report}");
}

#[test]
fn dev_edge_is_allowed_by_may_depend_on() {
    let report = run(&[dev("ostrel-core", "ostrel-backend")]);

    assert!(report.is_ok(), "{report}");
}

#[test]
fn dev_edge_outside_both_lists_fails() {
    let report = run(&[dev("ostrel-core", "ostrel-testkit")]);

    assert_eq!(
        report.violations,
        [forbidden_internal(
            "ostrel-core",
            "ostrel-testkit",
            DependencyKind::Dev
        )]
    );
}

#[test]
fn dev_may_depend_on_does_not_allow_a_normal_edge() {
    let report = run(&[normal("ostrel-backend-memory", "ostrel-testkit")]);

    assert_eq!(
        report.violations,
        [forbidden_internal(
            "ostrel-backend-memory",
            "ostrel-testkit",
            DependencyKind::Normal
        )]
    );
}

#[test]
fn external_dependency_matching_a_forbidden_glob_fails() {
    let report = run(&[
        normal("ostrel-core", "tonic"),
        build("ostrel-core", "tower-http"),
    ]);

    assert_eq!(
        report.violations,
        [
            forbidden_external("ostrel-core", "tonic", DependencyKind::Normal, "tonic"),
            forbidden_external("ostrel-core", "tower-http", DependencyKind::Build, "tower*"),
        ]
    );
}

#[test]
fn external_dev_dependencies_are_not_restricted() {
    let report = run(&[dev("ostrel-core", "tonic")]);

    assert!(report.is_ok(), "{report}");
}

#[test]
fn allowed_external_exception_lifts_the_ban() {
    let report = run(&[normal("ostrel-core", "tower-service")]);

    assert!(report.is_ok(), "{report}");
}

#[test]
fn crate_level_forbidden_external_applies() {
    let report = run(&[normal("ostrel-backend-memory", "redis")]);

    assert_eq!(
        report.violations,
        [forbidden_external(
            "ostrel-backend-memory",
            "redis",
            DependencyKind::Normal,
            "redis"
        )]
    );
}

#[test]
fn unrestricted_external_dependency_passes() {
    let report = run(&[
        normal("ostrel-core", "serde"),
        normal("ostrel-backend-memory", "tonic"),
    ]);

    assert!(report.is_ok(), "{report}");
}

#[test]
fn workspace_package_missing_from_the_rules_fails() {
    let mut packages = PACKAGES.to_vec();
    packages.push("ostrel-extra");

    let report = run_with(&packages, &[normal("ostrel-extra", "tonic")]);

    assert_eq!(
        report.violations,
        [Violation::UnlistedPackage(name("ostrel-extra"))]
    );
}

#[test]
fn rules_listing_a_crate_that_does_not_exist_fail() {
    let report = run_with(&["ostrel-backend", "ostrel-core", "ostrel-testkit"], &[]);

    assert_eq!(
        report.violations,
        [Violation::MissingPackage(name("ostrel-backend-memory"))]
    );
}

#[test]
fn violations_are_reported_one_per_line_with_a_summary() {
    let report = run(&[
        normal("ostrel-core", "ostrel-testkit"),
        dev("ostrel-core", "ostrel-backend-memory"),
        build("ostrel-core", "tonic"),
    ]);

    assert_eq!(
        report.to_string(),
        "ostrel-core → ostrel-backend-memory (dev): not in may_depend_on or dev_may_depend_on\n\
         ostrel-core → ostrel-testkit (normal): not in may_depend_on\n\
         ostrel-core → tonic (build): matches forbidden_external \"tonic\" and is not in allowed_external_exceptions\n\
         architecture: 3 violations"
    );
}

#[test]
fn package_level_violations_name_the_crate() {
    assert_eq!(
        Violation::UnlistedPackage(name("ostrel-extra")).to_string(),
        "ostrel-extra: workspace package is not listed in docs/architecture/dependency-rules.toml"
    );
    assert_eq!(
        Violation::MissingPackage(name("ostrel-gone")).to_string(),
        "ostrel-gone: listed in docs/architecture/dependency-rules.toml but not a workspace package"
    );
}

#[test]
fn clean_report_counts_the_checked_crates() {
    let report = run(&[]);

    assert_eq!(report.to_string(), "architecture: OK (4 crates checked)");
}

#[test]
fn single_violation_uses_the_singular() {
    let report = run(&[normal("ostrel-core", "tonic")]);

    assert!(
        report.to_string().ends_with("\narchitecture: 1 violation"),
        "{report}"
    );
}
