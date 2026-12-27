use ostrel_backend::{BackendError, LAYOUT_VERSION};

use crate::error::PostgresBackendError;

/// Layouts are numbered from 1, written as plain decimal text.
pub(crate) fn parse_layout(stored: &str) -> Result<u32, PostgresBackendError> {
    stored
        .parse::<u32>()
        .ok()
        .filter(|layout| *layout > 0 && layout.to_string() == stored)
        .ok_or_else(|| PostgresBackendError::LayoutUnreadable {
            stored: stored.to_owned(),
        })
}

pub(crate) fn check_migration_target(to: u32) -> Result<(), BackendError> {
    if to == LAYOUT_VERSION {
        Ok(())
    } else {
        Err(BackendError::Invalid {
            detail: format!(
                "cannot migrate to layout {to}: this node supports layout {LAYOUT_VERSION} only"
            ),
        })
    }
}

/// What a migration to a layout does to a schema, given the layout it finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LayoutAction {
    /// The schema has no layout: install the objects and record it.
    Install,
    /// The schema is at the layout already: install nothing the layout does not already hold.
    Keep,
    /// The schema is at the layout just before: install what the layout holds and record the target. A layout
    /// that only changes what another adapter keeps changes no object here.
    Advance,
}

/// What a migration to `to` does, given the layout `found`. The layout just before is a step; an older one
/// is no path, and a newer one is never downgraded.
pub(crate) fn layout_action(found: Option<u32>, to: u32) -> Result<LayoutAction, BackendError> {
    let Some(found) = found else {
        return Ok(LayoutAction::Install);
    };
    match found.cmp(&to) {
        std::cmp::Ordering::Equal => Ok(LayoutAction::Keep),
        std::cmp::Ordering::Greater => Err(BackendError::Conflict {
            detail: format!(
                "the backend layout {found} is newer than layout {to}; a migration never downgrades"
            ),
        }),
        std::cmp::Ordering::Less if found + 1 == to => Ok(LayoutAction::Advance),
        std::cmp::Ordering::Less => {
            Err(PostgresBackendError::NoMigrationPath { from: found, to }.into())
        }
    }
}

#[cfg(test)]
#[path = "layout_test.rs"]
mod layout_test;
