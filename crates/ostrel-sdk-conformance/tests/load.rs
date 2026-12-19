use ostrel_sdk_conformance::scenario::{LoadError, Scenario};

fn scenario_file(name: &str) -> String {
    format!("name: {name}\nsummary: s\nsteps: []\n")
}

#[test]
fn every_yaml_under_a_directory_is_loaded_in_the_order_of_its_names() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir(directory.path().join("caller")).unwrap();
    std::fs::write(directory.path().join("zebra.yaml"), scenario_file("zebra")).unwrap();
    std::fs::write(
        directory.path().join("caller/alpha.yaml"),
        scenario_file("alpha"),
    )
    .unwrap();
    std::fs::write(directory.path().join("notes.md"), "not a scenario").unwrap();

    let names: Vec<String> = Scenario::load_directory(directory.path())
        .unwrap()
        .into_iter()
        .map(|scenario| scenario.name)
        .collect();

    assert_eq!(names, ["alpha", "zebra"]);
}

#[test]
fn a_name_in_two_files_is_refused_with_both_paths() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir(directory.path().join("caller")).unwrap();
    std::fs::create_dir(directory.path().join("responder")).unwrap();
    std::fs::write(
        directory.path().join("caller/same.yaml"),
        scenario_file("same"),
    )
    .unwrap();
    std::fs::write(
        directory.path().join("responder/same.yaml"),
        scenario_file("same"),
    )
    .unwrap();

    let error = Scenario::load_directory(directory.path()).unwrap_err();

    assert_eq!(
        error,
        LoadError::Duplicate {
            name: "same".to_owned(),
            first: "caller/same.yaml".to_owned(),
            second: "responder/same.yaml".to_owned(),
        }
    );
}

#[test]
fn a_file_that_is_no_scenario_fails_the_load_with_its_scenario_name() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("broken.yaml"),
        "name: other\nsummary: s\nsteps: []\n",
    )
    .unwrap();

    let error = Scenario::load_directory(directory.path()).unwrap_err();

    assert!(
        matches!(&error, LoadError::Scenario(inner) if inner.scenario == "broken"),
        "{error}"
    );
}

#[test]
fn a_directory_that_does_not_exist_is_refused() {
    let error =
        Scenario::load_directory(std::path::Path::new("/nonexistent-scenarios")).unwrap_err();
    assert!(matches!(error, LoadError::Unreadable { .. }), "{error}");
}

#[test]
fn the_selftest_scenarios_the_repository_ships_all_load() {
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdks/conformance/selftest");
    let shipped = Scenario::load_directory(&root).unwrap();
    assert_ne!(shipped.len(), 0);
}
