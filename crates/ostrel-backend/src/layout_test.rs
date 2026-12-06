use super::*;

#[test]
fn this_release_writes_layout_two() {
    assert_eq!(LAYOUT_VERSION, 2);
}

#[test]
fn a_backend_without_a_layout_must_be_migrated() {
    assert_eq!(check_layout(None), Err(LayoutCheckError::NotMigrated));
}

#[test]
fn the_supported_layout_passes_the_check() {
    assert_eq!(check_layout(Some(LAYOUT_VERSION)), Ok(()));
}

#[test]
fn an_older_layout_must_be_migrated() {
    assert_eq!(
        check_layout(Some(0)),
        Err(LayoutCheckError::Older {
            found: 0,
            required: 2
        })
    );
}

#[test]
fn the_previous_layout_must_be_migrated() {
    assert_eq!(
        check_layout(Some(1)),
        Err(LayoutCheckError::Older {
            found: 1,
            required: 2
        })
    );
}

#[test]
fn a_newer_layout_is_refused() {
    assert_eq!(
        check_layout(Some(3)),
        Err(LayoutCheckError::Newer {
            found: 3,
            supported: 2
        })
    );
}

#[test]
fn a_node_of_the_previous_layout_is_refused_by_a_cluster_at_this_one() {
    assert_eq!(
        check_layout_for(1, Some(LAYOUT_VERSION)),
        Err(LayoutCheckError::Newer {
            found: 2,
            supported: 1
        })
    );
    assert_eq!(
        check_layout_for(LAYOUT_VERSION, Some(LAYOUT_VERSION)),
        Ok(())
    );
}

#[test]
fn layout_check_failures_tell_the_operator_what_to_do() {
    assert_eq!(
        LayoutCheckError::NotMigrated.to_string(),
        "the backend has no data layout yet: run ostrel migrate"
    );
    assert_eq!(
        LayoutCheckError::Older {
            found: 0,
            required: 2
        }
        .to_string(),
        "the backend layout 0 is older than layout 2 this node requires: run ostrel migrate"
    );
    assert_eq!(
        LayoutCheckError::Newer {
            found: 3,
            supported: 2
        }
        .to_string(),
        "the backend layout 3 is newer than layout 2 this node supports: upgrade the node"
    );
}
