use std::cmp::Ordering;

use ostrel_backend::BackendError;

use crate::error::RedisBackendError;

/// The data layout this adapter reads and writes. A node of layout N must keep working while nodes of layout
/// N−1 still run, or refuse to start with a clear message.
pub const LAYOUT_VERSION: u32 = 1;

/// Why a node must not start on the Backend's current layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LayoutCheckError {
    #[error("the backend has no data layout yet: run ostrel migrate")]
    NotMigrated,
    #[error(
        "the backend layout {found} is older than layout {required} this node requires: run ostrel migrate"
    )]
    Older { found: u32, required: u32 },
    #[error(
        "the backend layout {found} is newer than layout {supported} this node supports: upgrade the node"
    )]
    Newer { found: u32, supported: u32 },
}

/// Whether a node may start on a Backend whose layout version is `found`.
pub fn check_layout(found: Option<u32>) -> Result<(), LayoutCheckError> {
    let Some(found) = found else {
        return Err(LayoutCheckError::NotMigrated);
    };
    match found.cmp(&LAYOUT_VERSION) {
        Ordering::Less => Err(LayoutCheckError::Older {
            found,
            required: LAYOUT_VERSION,
        }),
        Ordering::Equal => Ok(()),
        Ordering::Greater => Err(LayoutCheckError::Newer {
            found,
            supported: LAYOUT_VERSION,
        }),
    }
}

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

/// What a migration to `to` achieved, given the layout it found (`None` when it wrote `to` itself).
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
        Ordering::Less => Err(RedisBackendError::NoMigrationPath { from: previous, to }.into()),
    }
}

#[cfg(test)]
#[path = "layout_test.rs"]
mod layout_test;
