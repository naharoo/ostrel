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

/// The layout a node migrates to `to` from: the one before it. Layout 3 only adds the `member_info:{op}` hashes,
/// which the members read repairs where one is missing, so the step is a rewrite of the version alone. Layout 4
/// stores the timeout a call was admitted with and the times its shard stamped, and keeps no call of an older layout. Layout 5
/// changes only what the Postgres adapter's functions do, so the step is a rewrite of the version alone.
pub(crate) fn migration_source(to: u32) -> u32 {
    to.saturating_sub(1)
}

/// What a migration to `to` achieved, given the layout it found (`None` when it wrote `to` itself).
pub(crate) fn migration_outcome(previous: Option<u32>, to: u32) -> Result<(), BackendError> {
    let Some(previous) = previous else {
        return Ok(());
    };
    match previous.cmp(&to) {
        Ordering::Equal => Ok(()),
        Ordering::Less if previous == migration_source(to) => Ok(()),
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
