use super::*;

#[test]
fn there_is_no_layout_before_the_first_migration() {
    assert_eq!(LayoutState::default().version(), None);
}

#[test]
fn migrating_to_the_supported_layout_writes_its_version() {
    let mut layout = LayoutState::default();

    layout.migrate(LAYOUT_VERSION).unwrap();

    assert_eq!(layout.version(), Some(LAYOUT_VERSION));
    assert_eq!(layout.version(), Some(5));
}

#[test]
fn migrating_again_keeps_the_version() {
    let mut layout = LayoutState::default();
    layout.migrate(LAYOUT_VERSION).unwrap();

    layout.migrate(LAYOUT_VERSION).unwrap();

    assert_eq!(layout.version(), Some(LAYOUT_VERSION));
}

#[test]
fn a_layout_below_the_first_is_unsupported() {
    let mut layout = LayoutState::default();

    assert_eq!(
        layout.migrate(0),
        Err(LayoutError::Unsupported { requested: 0 })
    );
    assert_eq!(layout.version(), None);
}

#[test]
fn a_layout_this_backend_does_not_know_is_unsupported_and_keeps_the_version() {
    let mut layout = LayoutState::default();
    layout.migrate(LAYOUT_VERSION).unwrap();

    for requested in [1, 2, 3, 4, 6] {
        assert_eq!(
            layout.migrate(requested),
            Err(LayoutError::Unsupported { requested })
        );
    }
    assert_eq!(layout.version(), Some(LAYOUT_VERSION));
}

#[test]
fn an_unsupported_layout_is_an_invalid_argument_naming_both_versions() {
    let error = BackendError::from(LayoutError::Unsupported { requested: 6 });

    assert!(
        matches!(&error, BackendError::Invalid { detail } if detail == "the memory backend supports layout 5 only, not 6"),
        "{error:?}"
    );
}
