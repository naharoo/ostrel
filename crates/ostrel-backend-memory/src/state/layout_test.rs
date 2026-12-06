use super::*;

#[test]
fn there_is_no_layout_before_the_first_migration() {
    assert_eq!(LayoutState::default().version(), None);
}

#[test]
fn migrating_to_the_supported_layout_writes_its_version() {
    let mut layout = LayoutState::default();

    layout.migrate(2).unwrap();

    assert_eq!(layout.version(), Some(2));
}

#[test]
fn migrating_again_keeps_the_version() {
    let mut layout = LayoutState::default();
    layout.migrate(2).unwrap();

    layout.migrate(2).unwrap();

    assert_eq!(layout.version(), Some(2));
}

#[test]
fn a_layout_below_the_first_is_unsupported() {
    let mut layout = LayoutState::default();

    assert_eq!(
        layout.migrate(0),
        Err(LayoutError::Unsupported { requested: 0 })
    );
    assert_eq!(
        layout.migrate(1),
        Err(LayoutError::Unsupported { requested: 1 })
    );
    assert_eq!(layout.version(), None);
}

#[test]
fn a_layout_this_backend_does_not_know_is_unsupported_and_keeps_the_version() {
    let mut layout = LayoutState::default();
    layout.migrate(2).unwrap();

    assert_eq!(
        layout.migrate(3),
        Err(LayoutError::Unsupported { requested: 3 })
    );
    assert_eq!(layout.version(), Some(2));
}

#[test]
fn an_unsupported_layout_is_an_invalid_argument_naming_both_versions() {
    let error = BackendError::from(LayoutError::Unsupported { requested: 3 });

    assert!(
        matches!(&error, BackendError::Invalid { detail } if detail == "the memory backend supports layout 2 only, not 3"),
        "{error:?}"
    );
}
