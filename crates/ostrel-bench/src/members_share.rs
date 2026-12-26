//! The share of the `members` script in what the scripts of an admission cost, which decides whether reading every
//! registration of an op on each admission is worth a change of its own.

use crate::claim_cost::ClaimWindow;

/// The Responders registered on the op the admission is measured with: the order of the Responders of a busy op.
pub const RESPONDERS: usize = 60;

/// Why an admission has no share to tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ShareError {
    #[error("the scripts of the admission took no time: there is no share to tell")]
    NoTime,
    #[error("the scripts of the admission ran no command: there is no share to tell")]
    NoCommands,
}

/// The share of the members script in an admission, in tenths of a percent, rounded down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Share {
    pub micros_tenths: u64,
    pub commands_tenths: u64,
}

fn tenths(part: u64, whole: u64) -> u64 {
    (u128::from(part) * 1_000 / u128::from(whole))
        .try_into()
        .unwrap_or(u64::MAX)
}

fn percent(tenths: u64) -> String {
    format!("{}.{}", tenths / 10, tenths % 10)
}

/// The share of `members` in the admission that is `members` and `others` together.
///
/// # Errors
///
/// An admission whose scripts took no time or ran no command.
pub fn share_of(members: ClaimWindow, others: ClaimWindow) -> Result<Share, ShareError> {
    let micros = members.script_usec + others.script_usec;
    let commands = members.commands + others.commands;
    if micros == 0 {
        return Err(ShareError::NoTime);
    }
    if commands == 0 {
        return Err(ShareError::NoCommands);
    }
    Ok(Share {
        micros_tenths: tenths(members.script_usec, micros),
        commands_tenths: tenths(members.commands, commands),
    })
}

/// The line that tells the share of the members script in an admission with [`RESPONDERS`] Responders.
///
/// # Errors
///
/// An admission with no share.
pub fn share_line(members: &ClaimWindow, others: &ClaimWindow) -> Result<String, ShareError> {
    let share = share_of(*members, *others)?;
    Ok(format!(
        "members share of an admission with {RESPONDERS} Responders: {} % of {} us of script time ({} of {}), {} % of {} commands ({} of {}); {} scripts in all",
        percent(share.micros_tenths),
        members.script_usec + others.script_usec,
        members.script_usec,
        members.script_usec + others.script_usec,
        percent(share.commands_tenths),
        members.commands + others.commands,
        members.commands,
        members.commands + others.commands,
        members.scripts + others.scripts,
    ))
}

#[cfg(test)]
#[path = "members_share_test.rs"]
mod members_share_test;
