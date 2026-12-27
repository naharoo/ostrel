use ostrel_backend::{BackendError, LAYOUT_VERSION};

use super::*;
use crate::error::PostgresBackendError;

#[test]
fn a_layout_is_plain_decimal_text_from_one() {
    assert_eq!(parse_layout("1").unwrap(), 1);
    assert_eq!(parse_layout("2").unwrap(), 2);
    assert_eq!(parse_layout("4294967295").unwrap(), u32::MAX);
}

#[test]
fn text_that_is_not_a_layout_is_unreadable() {
    for stored in [
        "",
        "0",
        "02",
        "+2",
        "-1",
        " 2",
        "2 ",
        "two",
        "2.0",
        "4294967296",
    ] {
        assert_eq!(
            parse_layout(stored).unwrap_err(),
            PostgresBackendError::LayoutUnreadable {
                stored: stored.to_owned()
            },
            "{stored:?}"
        );
    }
}

#[test]
fn only_the_layout_this_node_supports_is_a_migration_target() {
    assert!(check_migration_target(LAYOUT_VERSION).is_ok());
    for to in [0, 1, LAYOUT_VERSION + 1] {
        let error = check_migration_target(to).unwrap_err();

        assert!(
            matches!(&error, BackendError::Invalid { detail }
                if *detail == format!("cannot migrate to layout {to}: this node supports layout {LAYOUT_VERSION} only")),
            "{to}: {error:?}"
        );
    }
}

#[test]
fn a_schema_without_a_layout_is_migrated_to_the_target() {
    assert_eq!(layout_action(None, 2).unwrap(), LayoutAction::Install);
}

#[test]
fn a_schema_at_the_target_is_left_as_it_is() {
    assert_eq!(layout_action(Some(2), 2).unwrap(), LayoutAction::Keep);
}

#[test]
fn a_newer_layout_is_never_downgraded() {
    let error = layout_action(Some(3), 2).unwrap_err();

    assert!(
        matches!(&error, BackendError::Conflict { detail }
            if detail == "the backend layout 3 is newer than layout 2; a migration never downgrades"),
        "{error:?}"
    );
}

#[test]
fn the_layout_just_before_the_target_is_advanced_by_recording_the_target() {
    assert_eq!(layout_action(Some(2), 3).unwrap(), LayoutAction::Advance);
}

#[test]
fn an_older_layout_has_no_migration_path_because_no_older_layout_was_ever_written() {
    let error = layout_action(Some(1), 3).unwrap_err();

    let BackendError::Internal { source } = error else {
        panic!("{error:?}");
    };
    assert_eq!(
        source.downcast_ref::<PostgresBackendError>(),
        Some(&PostgresBackendError::NoMigrationPath { from: 1, to: 3 })
    );
}
