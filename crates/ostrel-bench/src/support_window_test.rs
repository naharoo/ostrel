use super::{Status, WindowError, announced_version, check, check_nodes};

const SDK: &str = "0.9.3";

fn metrics_of(version: &str) -> String {
    format!(
        "# TYPE ostrel_build_info gauge\nostrel_build_info{{version=\"{version}\",protocol=\"v1\",node=\"n1\"}} 1\n"
    )
}

#[test]
fn a_node_of_the_same_minor_is_supported() {
    assert_eq!(check("a", "0.9.0", SDK), Ok(Status::Supported));
}

#[test]
fn a_node_four_minors_ahead_is_still_supported() {
    assert_eq!(check("a", "0.13.0", SDK), Ok(Status::Supported));
}

#[test]
fn a_node_five_minors_ahead_deprecates_the_sdk_but_serves_it() {
    assert_eq!(check("a", "0.14.2", SDK), Ok(Status::Deprecated));
}

#[test]
fn a_node_six_minors_ahead_still_serves_the_sdk_as_deprecated() {
    assert_eq!(check("a", "0.15.0", SDK), Ok(Status::Deprecated));
}

#[test]
fn a_node_seven_minors_ahead_refuses_the_sdk() {
    assert_eq!(
        check("node-b", "0.16.0", SDK),
        Err(WindowError::Unsupported {
            node: "node-b".to_owned(),
            node_version: "0.16.0".to_owned(),
            sdk_version: SDK.to_owned(),
        })
    );
}

#[test]
fn a_node_of_an_older_minor_than_the_sdk_serves_it() {
    assert_eq!(check("a", "0.2.0", SDK), Ok(Status::Supported));
}

#[test]
fn a_node_of_another_major_is_outside_the_window() {
    assert_eq!(
        check("node-c", "1.9.0", SDK),
        Err(WindowError::OtherMajor {
            node: "node-c".to_owned(),
            node_version: "1.9.0".to_owned(),
            sdk_version: SDK.to_owned(),
        })
    );
}

#[test]
fn a_prerelease_suffix_does_not_change_the_minor() {
    assert_eq!(check("a", "0.9.0-rc.1", SDK), Ok(Status::Supported));
}

#[test]
fn a_version_that_is_not_semantic_is_refused_with_the_text() {
    assert_eq!(
        check("node-d", "nine", SDK),
        Err(WindowError::Malformed {
            node: "node-d".to_owned(),
            version: "nine".to_owned(),
        })
    );
    assert_eq!(
        check("node-d", "0.9", SDK),
        Err(WindowError::Malformed {
            node: "node-d".to_owned(),
            version: "0.9".to_owned(),
        })
    );
}

#[test]
fn the_version_a_node_announces_is_the_label_of_its_build_info() {
    assert_eq!(
        announced_version("a", &metrics_of("0.9.1")),
        Ok("0.9.1".to_owned())
    );
}

#[test]
fn a_node_whose_metrics_carry_no_build_info_announces_nothing() {
    assert_eq!(
        announced_version("node-e", "ostrel_connections{listener=\"grpc\"} 3\n"),
        Err(WindowError::NoVersion {
            node: "node-e".to_owned()
        })
    );
}

#[test]
fn the_errors_say_which_node_and_which_versions() {
    assert_eq!(
        WindowError::Unsupported {
            node: "node-b".to_owned(),
            node_version: "0.16.0".to_owned(),
            sdk_version: SDK.to_owned(),
        }
        .to_string(),
        "node node-b announced version 0.16.0, which no longer serves this harness's SDK 0.9.3: outside the support window"
    );
    assert_eq!(
        WindowError::OtherMajor {
            node: "node-c".to_owned(),
            node_version: "1.9.0".to_owned(),
            sdk_version: SDK.to_owned(),
        }
        .to_string(),
        "node node-c announced version 1.9.0, of another major than this harness's SDK 0.9.3: outside the support window"
    );
    assert_eq!(
        WindowError::NoVersion {
            node: "node-e".to_owned()
        }
        .to_string(),
        "node node-e announced no version: its /metrics has no ostrel_build_info"
    );
    assert_eq!(
        WindowError::Malformed {
            node: "node-d".to_owned(),
            version: "nine".to_owned(),
        }
        .to_string(),
        "node node-d announced the version `nine`, which is not a semantic version"
    );
}

fn node(name: &str, version: &str) -> (String, String) {
    (name.to_owned(), metrics_of(version))
}

#[test]
fn every_node_inside_the_window_is_listed_with_its_status_in_node_order() {
    assert_eq!(
        check_nodes(
            &[node("a", "0.9.1"), node("b", "0.15.0"), node("c", "0.9.0")],
            SDK
        ),
        Ok(vec![
            ("a".to_owned(), Status::Supported),
            ("b".to_owned(), Status::Deprecated),
            ("c".to_owned(), Status::Supported),
        ])
    );
}

#[test]
fn the_first_node_outside_the_window_ends_the_check_naming_itself() {
    assert_eq!(
        check_nodes(
            &[node("a", "0.9.1"), node("b", "0.16.0"), node("c", "1.0.0")],
            SDK
        ),
        Err(WindowError::Unsupported {
            node: "b".to_owned(),
            node_version: "0.16.0".to_owned(),
            sdk_version: SDK.to_owned(),
        })
    );
}

#[test]
fn a_node_that_announces_no_version_ends_the_check_naming_itself() {
    assert_eq!(
        check_nodes(
            &[
                node("a", "0.9.1"),
                ("b".to_owned(), "ostrel_up 1\n".to_owned())
            ],
            SDK
        ),
        Err(WindowError::NoVersion {
            node: "b".to_owned()
        })
    );
}
