//! The Rust examples of the spec's caller and responder API are the text of two example files the tree
//! compiles, so a change of the sdk that breaks an example fails the build and a change of an example that the
//! spec does not show fails here.

use std::error::Error;
use std::fs;
use std::path::PathBuf;

const SPEC: &str = "docs/spec/30-sdks-codegen.md";

fn from_the_repository(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path)
}

/// The lines of an example between its markers, as the spec shows them: indented by four spaces less.
fn shown(example: &str) -> Result<String, Box<dyn Error>> {
    let source = fs::read_to_string(from_the_repository(example))?;
    let mut lines = source
        .lines()
        .skip_while(|line| line.trim() != "// spec:begin")
        .skip(1)
        .take_while(|line| line.trim() != "// spec:end")
        .map(|line| line.strip_prefix("    ").unwrap_or(line));
    let first = lines
        .next()
        .ok_or("the example has no text between its markers")?;
    Ok(std::iter::once(first)
        .chain(lines)
        .collect::<Vec<_>>()
        .join("\n"))
}

#[test]
fn the_spec_shows_the_caller_example_the_tree_compiles() -> Result<(), Box<dyn Error>> {
    let spec = fs::read_to_string(from_the_repository(SPEC))?;

    let example = shown("crates/ostrel-sdk/examples/caller_api.rs")?;

    assert!(
        spec.contains(&example),
        "the spec does not show the caller example:\n{example}"
    );
    Ok(())
}

#[test]
fn the_spec_shows_the_responder_example_the_tree_compiles() -> Result<(), Box<dyn Error>> {
    let spec = fs::read_to_string(from_the_repository(SPEC))?;

    let example = shown("crates/ostrel-sdk/examples/responder_api.rs")?;

    assert!(
        spec.contains(&example),
        "the spec does not show the responder example:\n{example}"
    );
    Ok(())
}
