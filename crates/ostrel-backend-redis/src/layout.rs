use std::cmp::Ordering;

use ostrel_backend::{BackendError, LAYOUT_VERSION};

use crate::error::RedisBackendError;

/// Layouts are numbered from 1, written as plain decimal text.
pub(crate) fn parse_layout(stored: &str) -> Result<u32, RedisBackendError> {
    stored
        .parse::<u32>()
        .ok()
        .filter(|layout| *layout > 0 && layout.to_string() == stored)
        .ok_or_else(|| RedisBackendError::LayoutUnreadable {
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

/// What a migration to `to` achieved, given the layout it found (`None` when it wrote `to` itself). The previous
/// layout stores nothing in a shape the next cannot read, so its only migration is writing the version.
pub(crate) fn migration_outcome(previous: Option<u32>, to: u32) -> Result<(), BackendError> {
    let Some(previous) = previous else {
        return Ok(());
    };
    match previous.cmp(&to) {
        Ordering::Equal => Ok(()),
        Ordering::Greater => Err(BackendError::Conflict {
            detail: format!(
                "the backend layout {previous} is newer than layout {to}; a migration never downgrades"
            ),
        }),
        Ordering::Less => Ok(()),
    }
}

#[cfg(test)]
#[path = "layout_test.rs"]
mod layout_test;
