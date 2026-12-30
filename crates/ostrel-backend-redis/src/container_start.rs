//! How many containers start at once, across every process of a test run.
//!
//! The tests of a run are one process each, and every sharded test starts a container per shard. Started all at
//! once on a machine whose Docker daemon is a virtual machine, they leave the host's forwarder opening the published
//! ports so late that a server which said it was ready is refused for longer than any bound a start should have. A
//! start therefore takes one of a few slots, which are advisory locks on files of the temporary directory: the
//! operating system frees a slot when its holder ends, whatever way it ends.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How many containers start at once.
const SLOTS: u16 = 3;

/// How long a start waits for a slot. A whole run's tests queue behind three slots, so the wait is as long as the
/// queue (hundreds of tests, tens of seconds each): this only ends a wait that nothing can end, since the holders
/// of the slots are themselves bounded by the readiness bound of their container.
const QUEUE: Duration = Duration::from_hours(6);

const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// One of the slots, held until it is dropped.
#[derive(Debug)]
pub(crate) struct StartPermit {
    _slot: File,
}

/// Why no slot was given.
#[derive(Debug, thiserror::Error)]
pub(crate) enum StartSlotError {
    #[error("none of the {slots} container start slots was released within {within:?}")]
    Queued { slots: u16, within: Duration },
    #[error("the container start slot {} cannot be used: {source}", path.display())]
    Unusable { path: PathBuf, source: io::Error },
}

/// A slot of the temporary directory's, once one is free.
///
/// # Errors
///
/// [`StartSlotError::Queued`] when no slot came free in time, and [`StartSlotError::Unusable`] when a slot's file
/// cannot be opened or locked: the harness cannot say what it was meant to bound.
pub(crate) async fn permit() -> Result<StartPermit, StartSlotError> {
    permit_in(&std::env::temp_dir(), SLOTS, QUEUE).await
}

/// A slot of `slots` kept as files in `directory`, once one is free within `within`.
pub(crate) async fn permit_in(
    directory: &Path,
    slots: u16,
    within: Duration,
) -> Result<StartPermit, StartSlotError> {
    let waiting = async {
        loop {
            for slot in 0..slots {
                if let Some(held) = try_hold(directory, slot)? {
                    return Ok(held);
                }
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    };
    tokio::time::timeout(within, waiting)
        .await
        .unwrap_or(Err(StartSlotError::Queued { slots, within }))
}

fn try_hold(directory: &Path, slot: u16) -> Result<Option<StartPermit>, StartSlotError> {
    let path = directory.join(format!("ostrel-redis-tests-start-{slot}.lock"));
    let unusable = |source| StartSlotError::Unusable {
        path: path.clone(),
        source,
    };
    let file = open_for_everyone(&path).map_err(unusable)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(StartPermit { _slot: file })),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(error)) => Err(unusable(error)),
    }
}

/// The file of a slot, which another user of the machine may have made first.
fn open_for_everyone(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    match file.set_permissions(std::fs::Permissions::from_mode(0o666)) {
        Ok(()) => {}
        // Not the owner: the owner made it open to everyone.
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {}
        Err(error) => return Err(error),
    }
    Ok(file)
}
