//! The embedded node is behind the `node` feature, so a crate that takes the contract fixtures alone does not
//! link it.

const MANIFEST: &str = include_str!("../Cargo.toml");

fn line_of(prefix: &str) -> &'static str {
    MANIFEST
        .lines()
        .find(|line| line.starts_with(prefix))
        .unwrap_or("")
}

#[test]
fn the_node_is_an_optional_dependency() {
    assert!(
        line_of("ostrel = ").contains("optional = true"),
        "{}",
        line_of("ostrel = ")
    );
}

#[test]
fn the_crates_only_the_node_uses_are_optional_dependencies() {
    for name in ["ostrel-registry = ", "bytes = "] {
        assert!(
            line_of(name).contains("optional = true"),
            "{}",
            line_of(name)
        );
    }
}

#[test]
fn no_feature_is_on_by_default() {
    assert_eq!(line_of("default = "), "");
}

#[test]
fn the_node_feature_enables_the_node_and_what_only_it_uses() {
    assert_eq!(
        line_of("node = "),
        r#"node = ["dep:ostrel", "dep:ostrel-registry", "dep:bytes"]"#
    );
}
