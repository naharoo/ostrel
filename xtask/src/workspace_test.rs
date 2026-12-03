use serde_json::json;

use super::*;

const CRATES_IO: &str = "registry+https://github.com/rust-lang/crates.io-index";

fn metadata() -> String {
    json!({
        "workspace_root": "/repo",
        "packages": [
            {
                "name": "ostrel-core",
                "dependencies": [
                    { "name": "ostrel-backend", "kind": null, "source": null, "path": "/repo/crates/ostrel-backend" },
                    { "name": "serde", "kind": null, "source": CRATES_IO },
                    { "name": "serde", "kind": null, "source": CRATES_IO, "target": "cfg(unix)" },
                    { "name": "ostrel-testkit", "kind": "dev", "source": null },
                    { "name": "prost-build", "kind": "build", "source": CRATES_IO }
                ]
            },
            { "name": "ostrel-backend", "dependencies": [] },
            { "name": "ostrel-testkit", "dependencies": [] }
        ],
        "workspace_members": [],
        "version": 1
    })
    .to_string()
}

fn dependency(name: &str, kind: DependencyKind, origin: Origin) -> Dependency {
    Dependency {
        name: CrateName::from(name),
        kind,
        origin,
    }
}

#[test]
fn reads_the_workspace_root() {
    let workspace = Workspace::from_metadata_json(&metadata()).unwrap();

    assert_eq!(workspace.root(), Path::new("/repo"));
}

#[test]
fn lists_every_package_by_name() {
    let workspace = Workspace::from_metadata_json(&metadata()).unwrap();

    let names: Vec<&str> = workspace
        .packages()
        .map(|package| package.name.as_str())
        .collect();
    assert_eq!(names, ["ostrel-backend", "ostrel-core", "ostrel-testkit"]);
}

#[test]
fn classifies_dependencies_by_kind_and_origin() {
    let workspace = Workspace::from_metadata_json(&metadata()).unwrap();

    let core = workspace.package(&CrateName::from("ostrel-core")).unwrap();
    let expected = BTreeSet::from([
        dependency("ostrel-backend", DependencyKind::Normal, Origin::Workspace),
        dependency("serde", DependencyKind::Normal, Origin::External),
        dependency("ostrel-testkit", DependencyKind::Dev, Origin::Workspace),
        dependency("prost-build", DependencyKind::Build, Origin::External),
    ]);
    assert_eq!(core.dependencies, expected);
}

fn json_source(error: &MetadataError) -> Option<String> {
    error
        .source()
        .and_then(|source| source.downcast_ref::<serde_json::Error>())
        .map(ToString::to_string)
}

#[test]
fn metadata_error_leaves_the_json_detail_to_its_source() {
    let error = Workspace::from_metadata_json("{ not json").unwrap_err();

    assert_eq!(error.to_string(), "cannot read cargo metadata output");
}

#[test]
fn malformed_json_is_an_error() {
    let error = Workspace::from_metadata_json("{ not json").unwrap_err();

    assert_eq!(
        json_source(&error).as_deref(),
        Some("key must be a string at line 1 column 3")
    );
}

#[test]
fn unknown_dependency_kind_is_an_error() {
    let json = json!({
        "workspace_root": "/repo",
        "packages": [{ "name": "a", "dependencies": [{ "name": "b", "kind": "weird" }] }]
    })
    .to_string();

    let error = Workspace::from_metadata_json(&json).unwrap_err();

    assert_eq!(
        json_source(&error).as_deref(),
        Some("unknown variant `weird`, expected `build` or `dev` at line 1 column 45")
    );
}
