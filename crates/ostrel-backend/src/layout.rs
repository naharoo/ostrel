//! The data layout every Backend writes, and the check a node makes before it starts on one.

use std::cmp::Ordering;

/// The data layout this release reads and writes, whatever Backend holds it. A node of layout N must keep working while nodes of layout
/// N−1 still run, or refuse to start with a clear message. Layout 2 stores nothing in a shape layout 1 cannot read, but a node of layout 1
/// mishandles the calls of layout 2 nodes (retries, waiting, Broadcast, progress), so it must refuse to start on a cluster at layout 2.
pub const LAYOUT_VERSION: u32 = 2;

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
    check_layout_for(LAYOUT_VERSION, found)
}

fn check_layout_for(supported: u32, found: Option<u32>) -> Result<(), LayoutCheckError> {
    let Some(found) = found else {
        return Err(LayoutCheckError::NotMigrated);
    };
    match found.cmp(&supported) {
        Ordering::Less => Err(LayoutCheckError::Older {
            found,
            required: supported,
        }),
        Ordering::Equal => Ok(()),
        Ordering::Greater => Err(LayoutCheckError::Newer { found, supported }),
    }
}

#[cfg(test)]
#[path = "layout_test.rs"]
mod layout_test;
