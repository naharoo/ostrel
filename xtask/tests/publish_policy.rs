//! Which crates of the workspace may be published: exactly the three the release publishes, and every other crate
//! refuses to be, so that no one has to remember not to run `cargo publish` in it.

use std::collections::BTreeSet;
use std::error::Error;
use std::process::Command;

use serde_json::Value;

const PUBLISHED: [&str; 3] = ["ostrel-codegen", "ostrel-gateway-proto", "ostrel-sdk"];

/// The names of the workspace packages whose manifest does not forbid publishing (a `publish` that is not `[]`).
fn publishable(metadata: &str) -> Result<BTreeSet<String>, Box<dyn Error>> {
    let metadata: Value = serde_json::from_str(metadata)?;
    let packages = metadata
        .get("packages")
        .and_then(Value::as_array)
        .ok_or("the metadata lists no packages")?;
    Ok(packages
        .iter()
        .filter(|package| package.get("publish") != Some(&serde_json::json!([])))
        .filter_map(|package| package.get("name")?.as_str().map(str::to_owned))
        .collect())
}

#[test]
fn only_the_published_crates_can_be_published() -> Result<(), Box<dyn Error>> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
        ])
        .output()?;
    assert!(output.status.success(), "cargo metadata failed");

    let found = publishable(&String::from_utf8(output.stdout)?)?;

    assert_eq!(
        found,
        PUBLISHED.iter().map(|name| (*name).to_owned()).collect()
    );
    Ok(())
}

#[test]
fn a_crate_with_no_publish_field_is_publishable_and_one_with_an_empty_list_is_not()
-> Result<(), Box<dyn Error>> {
    let metadata = r#"{"packages":[
        {"name":"a","publish":null},
        {"name":"b","publish":[]},
        {"name":"c","publish":["crates-io"]}
    ]}"#;

    assert_eq!(
        publishable(metadata)?,
        ["a", "c"].iter().map(|name| (*name).to_owned()).collect()
    );
    Ok(())
}
