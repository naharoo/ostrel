use super::*;

#[test]
fn this_release_writes_layout_one() {
    assert_eq!(LAYOUT_VERSION, 1);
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
            required: 1
        })
    );
}

#[test]
fn a_newer_layout_is_refused() {
    assert_eq!(
        check_layout(Some(2)),
        Err(LayoutCheckError::Newer {
            found: 2,
            supported: 1
        })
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
            required: 1
        }
        .to_string(),
        "the backend layout 0 is older than layout 1 this node requires: run ostrel migrate"
    );
    assert_eq!(
        LayoutCheckError::Newer {
            found: 2,
            supported: 1
        }
        .to_string(),
        "the backend layout 2 is newer than layout 1 this node supports: upgrade the node"
    );
}
