use ostrel_backend::BackendError;

use super::*;
use crate::error::RedisBackendError;

fn internal_source(error: &BackendError) -> &RedisBackendError {
    let BackendError::Internal { source } = error else {
        panic!("expected an internal error, got {error:?}");
    };
    source.downcast_ref::<RedisBackendError>().unwrap()
}

#[test]
fn this_adapter_writes_layout_one() {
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

#[test]
fn a_stored_layout_is_a_positive_decimal_number() {
    assert_eq!(parse_layout("1").unwrap(), 1);
    assert_eq!(parse_layout("42").unwrap(), 42);
}

#[test]
fn a_stored_layout_that_is_not_a_positive_decimal_number_is_unreadable() {
    for stored in ["", "0", "-1", " 1", "1.0", "one", "4294967296"] {
        let error = parse_layout(stored).unwrap_err();

        assert_eq!(
            error,
            RedisBackendError::LayoutUnreadable {
                stored: stored.to_owned()
            },
            "{stored:?}"
        );
    }
}

#[test]
fn migrating_to_the_supported_layout_is_allowed() {
    assert_eq!(
        check_migration_target(LAYOUT_VERSION).map_err(|error| error.to_string()),
        Ok(())
    );
}

#[test]
fn migrating_to_any_other_layout_is_invalid() {
    for to in [0, 2, u32::MAX] {
        let error = check_migration_target(to).unwrap_err();

        let BackendError::Invalid { detail } = &error else {
            panic!("expected an invalid request, got {error:?}");
        };
        assert_eq!(
            detail,
            &format!("cannot migrate to layout {to}: this node supports layout 1 only")
        );
    }
}

#[test]
fn a_migration_that_wrote_the_layout_succeeds() {
    assert_eq!(
        migration_outcome(None, 1).map_err(|error| error.to_string()),
        Ok(())
    );
}

#[test]
fn a_migration_to_the_layout_already_there_succeeds() {
    assert_eq!(
        migration_outcome(Some(1), 1).map_err(|error| error.to_string()),
        Ok(())
    );
}

#[test]
fn a_migration_never_downgrades_a_newer_layout() {
    let error = migration_outcome(Some(2), 1).unwrap_err();

    let BackendError::Conflict { detail } = &error else {
        panic!("expected a conflict, got {error:?}");
    };
    assert_eq!(
        detail,
        "the backend layout 2 is newer than layout 1; a migration never downgrades"
    );
}

#[test]
fn a_migration_from_an_older_layout_without_a_migration_path_fails_internally() {
    let error = migration_outcome(Some(1), 2).unwrap_err();

    assert_eq!(
        internal_source(&error),
        &RedisBackendError::NoMigrationPath { from: 1, to: 2 }
    );
}
