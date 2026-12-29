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
    for to in [0, 1, 2, 3, 4, 6, u32::MAX] {
        let error = check_migration_target(to).unwrap_err();

        let BackendError::Invalid { detail } = &error else {
            panic!("expected an invalid request, got {error:?}");
        };
        assert_eq!(
            detail,
            &format!("cannot migrate to layout {to}: this node supports layout 5 only")
        );
    }
}

#[test]
fn a_migration_that_wrote_the_layout_succeeds() {
    assert_eq!(
        migration_outcome(None, 3).map_err(|error| error.to_string()),
        Ok(())
    );
}

#[test]
fn a_migration_to_the_layout_already_there_succeeds() {
    assert_eq!(
        migration_outcome(Some(3), 3).map_err(|error| error.to_string()),
        Ok(())
    );
}

#[test]
fn a_migration_never_downgrades_a_newer_layout() {
    let error = migration_outcome(Some(6), 5).unwrap_err();

    let BackendError::Conflict { detail } = &error else {
        panic!("expected a conflict, got {error:?}");
    };
    assert_eq!(
        detail,
        "the backend layout 6 is newer than layout 5; a migration never downgrades"
    );
}

#[test]
fn a_migration_from_an_older_layout_without_a_migration_path_fails_internally() {
    let error = migration_outcome(Some(1), 3).unwrap_err();

    assert_eq!(
        internal_source(&error),
        &RedisBackendError::NoMigrationPath { from: 1, to: 3 }
    );
}

#[test]
fn a_migration_from_the_layout_just_before_is_a_step_and_succeeds() {
    assert_eq!(
        migration_outcome(Some(2), 3).map_err(|error| error.to_string()),
        Ok(())
    );
}
