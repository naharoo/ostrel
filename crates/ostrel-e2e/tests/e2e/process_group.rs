//! A process group a test started and must leave empty, however the test ends. Nothing goes through a shell (a
//! shell's `kill` is a builtin whose options differ between shells): the `kill` program is run directly, and a
//! check that could not be made is never read as an empty group.

use std::cell::Cell;
use std::io;
use std::process::Stdio;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Signal {
    /// Delivers nothing: only says whether the group has a process.
    Check,
    Kill,
}

pub(crate) trait Signals {
    /// Whether the signal reached a process of the group; an error where it could not even be tried.
    fn send(&self, signal: Signal, group: u32) -> io::Result<bool>;
}

/// The `kill` program of the system, run without a shell.
pub(crate) struct KillProgram;

impl Signals for KillProgram {
    fn send(&self, signal: Signal, group: u32) -> io::Result<bool> {
        let option = match signal {
            Signal::Check => "-0",
            Signal::Kill => "-KILL",
        };
        std::process::Command::new("kill")
            .args([option, "--", &format!("-{group}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
    }
}

/// The process group of a child started with `process_group(0)`. Dropping it ends whatever of the group is left,
/// unless a check has already found the group empty: its number may be some other process's by then.
pub(crate) struct Group<S: Signals = KillProgram> {
    id: u32,
    signals: S,
    confirmed_empty: Cell<bool>,
}

impl Group {
    pub(crate) fn new(id: u32) -> Self {
        Self::with(id, KillProgram)
    }
}

impl<S: Signals> Group<S> {
    pub(crate) fn with(id: u32, signals: S) -> Self {
        Self {
            id,
            signals,
            confirmed_empty: Cell::new(false),
        }
    }

    /// Whether the group is certainly empty: a check that could not be made says it is not.
    pub(crate) fn is_gone(&self) -> bool {
        if self.confirmed_empty.get() {
            return true;
        }
        match self.signals.send(Signal::Check, self.id) {
            Ok(false) => {
                self.confirmed_empty.set(true);
                true
            }
            Ok(true) | Err(_) => false,
        }
    }
}

impl<S: Signals> Drop for Group<S> {
    fn drop(&mut self) {
        if !self.confirmed_empty.get() {
            drop(self.signals.send(Signal::Kill, self.id));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::process::Stdio;

    use ostrel_e2e::wait::{GRACE, until};
    use tokio::process::Command;

    use super::{Group, Signal, Signals};

    /// Answers each check from a script and records every signal sent.
    struct Scripted<'a> {
        sent: &'a RefCell<Vec<Signal>>,
        checks: RefCell<Vec<std::io::Result<bool>>>,
    }

    impl Signals for Scripted<'_> {
        fn send(&self, signal: Signal, _group: u32) -> std::io::Result<bool> {
            self.sent.borrow_mut().push(signal);
            match signal {
                Signal::Check => self.checks.borrow_mut().remove(0),
                Signal::Kill => Ok(true),
            }
        }
    }

    fn scripted(sent: &RefCell<Vec<Signal>>, checks: Vec<std::io::Result<bool>>) -> Scripted<'_> {
        Scripted {
            sent,
            checks: RefCell::new(checks),
        }
    }

    #[test]
    fn a_group_a_check_found_alive_is_killed_when_dropped() {
        let sent = RefCell::new(Vec::new());
        let group = Group::with(7, scripted(&sent, vec![Ok(true)]));
        assert!(!group.is_gone());
        drop(group);
        assert_eq!(*sent.borrow(), [Signal::Check, Signal::Kill]);
    }

    #[test]
    fn a_group_found_empty_is_never_signalled_again_not_even_when_dropped() {
        let sent = RefCell::new(Vec::new());
        let group = Group::with(7, scripted(&sent, vec![Ok(false)]));
        assert!(group.is_gone());
        assert!(group.is_gone());
        drop(group);
        assert_eq!(*sent.borrow(), [Signal::Check]);
    }

    #[test]
    fn a_check_that_could_not_be_made_is_not_an_empty_group_and_the_drop_still_kills() {
        let sent = RefCell::new(Vec::new());
        let failed = Err(std::io::Error::other("no kill program"));
        let group = Group::with(7, scripted(&sent, vec![failed]));
        assert!(!group.is_gone());
        drop(group);
        assert_eq!(*sent.borrow(), [Signal::Check, Signal::Kill]);
    }

    /// The real program, on a real group of two processes that this test reaps (a process nobody reaps stays in its
    /// group as a zombie, which is how a group never reads empty): alive while they run, empty once killed.
    #[tokio::test]
    async fn the_kill_program_sees_a_living_group_and_a_dropped_group_is_empty_afterwards() {
        let mut leader = Command::new("sleep")
            .arg("600")
            .stdin(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("a group leader starts");
        let id = leader.id().expect("a process id");
        let mut member = Command::new("sleep")
            .arg("600")
            .stdin(Stdio::null())
            .process_group(i32::try_from(id).expect("a process id fits"))
            .spawn()
            .expect("a second process joins the group");
        let group = Group::new(id);
        assert!(!group.is_gone(), "a living group reads as empty");
        drop(group);
        leader.wait().await.expect("the leader is reaped");
        member.wait().await.expect("the member is reaped");
        let witness = Group::new(id);
        until("the group to be empty", GRACE, || {
            std::future::ready(witness.is_gone().then_some(()))
        })
        .await
        .expect("the processes of the group were killed");
    }
}
