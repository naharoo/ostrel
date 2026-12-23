//! The files through which a scenario drops notifications of a node and holds its Backend calls, and through which
//! the node says that it did.
//!
//! The node reads `chaos-<launch>.arm` in the directory its environment names, `<launch>` being the launch token
//! the harness gave that start of the node, one directive per line:
//! `drop <Kind>` drops every notification of that kind that reaches the node, `hold <method>` holds every call
//! of that Backend method, and `hold-next <method> <n>` holds the first call of it that has not been held yet, one
//! such line for each call, each numbered `n` by the scenario's arming, so that a call that follows one held
//! passes. A directive stays armed until the file is removed; the calls a `hold-next` already held are not
//! forgotten by arming again, and a number is never used twice, so arming again after the file was removed holds
//! one more call. Each time the node does either it appends a line to `chaos-<launch>.ack`: `dropped <Kind>`,
//! `held <method>` or, for a `hold-next`, `held <method> <n>`. A scenario waits on that line, so that "the notification was lost" is a condition it
//! observed and never a guess. `fail-next <method> <n>` fails the first call of that method that has not been failed yet, one such line for
//! each call as for `hold-next`, with an ambiguous error and without the call reaching the Backend, and the node says `failed <method> <n>`. While a directive stands it applies to every notification of the kind, not to the
//! n-th: which of several notifications arrives first at a node is not an order a scenario can fix.
//! `hold notifications` holds the consumer of the subscription of the node's own channel: it says
//! `held notifications` and reads nothing until the directive is released, so the notifications pile up in the
//! subscription's inbox; `hold call-notifications` holds the consumer of each subscription of a call channel the
//! same way and says `held call-notifications`; and `report CancelAttempt` says `reached CancelAttempt <call id>` for each stop notice
//! a subscription delivers, `report ContractsChanged` says `reached ContractsChanged <seq>` for each change of
//! the contracts, in the order a subscription delivers them; `report Enqueued` says `reached Enqueued` each time a
//! subscriber is given the notification that a call was queued. The node reads its Backend notifications from one
//! pub/sub connection, in publish order, so a change of the contracts published after other notices is reached
//! only once the hub has taken the others in.
//!
//! `pause-next <method> <n>` holds the answer of the first call of that method that has not been paused yet, after
//! the Backend applied the call, until the directive is released, and the node says `paused <method> <n>`. The one
//! method a pause names is [`CLAIM_ANSWER`], which is no method of the port: the answer of a claim, held after the
//! Backend applied the claim and before its Session has read the answer. A pause is released by the scenario and
//! woken through the probe of a node on a manual clock, which only such a node has.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ostrel::node::DecorateBackend;
use ostrel_backend::types::{Event, ExpiryKind};

use crate::chaos_backend::{ChaosBackend, Interference};
use crate::probe;
use crate::shared_clock::{CLOCK_FILE_NAME, ClockFile};
use crate::wait::{GRACE, Stalled, until};

/// The environment variable that names the directory of the files, which the node binary of the harness reads
/// and the `ostrel` binary does not.
pub const CHAOS_DIR_VAR: &str = "OSTREL_E2E_CHAOS_DIR";

/// The environment variable that names the launch of the node: one value for each start of a node, which its
/// files are named by, because a process id is reused once its process has ended.
pub const LAUNCH_TOKEN_VAR: &str = "OSTREL_E2E_LAUNCH_TOKEN";

/// The methods of the `Backend` port, each of which the node asks the interference about before it calls the
/// Backend, so that a `hold` directive can act on any of them.
pub(crate) const HOLDABLE_METHODS: [&str; 50] = [
    "now",
    "layout_version",
    "migrate",
    "put_revision",
    "delete_contract",
    "contracts",
    "revision",
    "revisions",
    "node_heartbeat",
    "node_leave",
    "nodes",
    "acquire_sampler",
    "release_sampler",
    "cluster_counts",
    "register",
    "renew",
    "deregister",
    "members",
    "registrations",
    "admit",
    "wait",
    "dispatch",
    "dispatch_and_claim",
    "claim_invocations",
    "complete",
    "resolve",
    "progress",
    "cancel",
    "call",
    "call_status",
    "calls",
    "result",
    "branch_results",
    "dedup_record",
    "grant",
    "stream_state",
    "append",
    "read",
    "streaming_calls_of",
    "claim_expired",
    "release_expired",
    "ack_expired",
    "sweep",
    "subscribe",
    "unsubscribe",
    "notify",
    "put_dek",
    "dek",
    "append_audit",
    "audit",
];

/// The name under which a scenario pauses the answer of the next claim of a registration, after the Backend applied
/// it: the claim is in flight for its Session, which cannot see what it took, and a call queued meanwhile is not
/// among it. It is no method of the port, so only a pause takes it.
pub const CLAIM_ANSWER: &str = "claim_invocations_answered";

fn claim_subject(kind: ExpiryKind) -> String {
    format!("claim_expired:{kind}")
}

/// The name of a kind of notification, as a directive writes it.
pub fn kind_of(event: &Event) -> &'static str {
    match event {
        Event::ContractsChanged { .. } => "ContractsChanged",
        Event::MembershipChanged { .. } => "MembershipChanged",
        Event::Enqueued { .. } => "Enqueued",
        Event::CallChanged { .. } => "CallChanged",
        Event::CancelAttempt { .. } => "CancelAttempt",
        Event::StreamActivity { .. } => "StreamActivity",
        Event::Delivery(_) => "Delivery",
    }
}

fn arm_file(dir: &Path, launch: &str) -> PathBuf {
    dir.join(format!("chaos-{launch}.arm"))
}

fn ack_file(dir: &Path, launch: &str) -> PathBuf {
    dir.join(format!("chaos-{launch}.ack"))
}

/// Why the environment of a node cannot say which files it interferes through.
#[derive(Debug, thiserror::Error)]
#[error("{CHAOS_DIR_VAR} names a directory and {LAUNCH_TOKEN_VAR} names no launch")]
pub struct NoLaunchToken;

/// The notice that a pause of this process ended: the probe of the node notifies it when the scenario says
/// `release`, and every paused call of the process looks at its pause again.
pub fn pauses_ended() -> Arc<tokio::sync::Notify> {
    static NOTICE: std::sync::OnceLock<Arc<tokio::sync::Notify>> = std::sync::OnceLock::new();
    Arc::clone(NOTICE.get_or_init(Arc::default))
}

/// The decoration of the node's Backend by the interference of the files in the directory `CHAOS_DIR_VAR`
/// names, or none where the environment names no directory.
pub fn decorator_from_environment() -> Result<DecorateBackend, NoLaunchToken> {
    decorator_of(
        std::env::var_os(CHAOS_DIR_VAR),
        std::env::var(LAUNCH_TOKEN_VAR).ok(),
    )
}

fn decorator_of(
    dir: Option<std::ffi::OsString>,
    launch: Option<String>,
) -> Result<DecorateBackend, NoLaunchToken> {
    let Some(dir) = dir else {
        return Ok(Box::new(|opened| opened));
    };
    let launch = launch
        .filter(|launch| !launch.is_empty())
        .ok_or(NoLaunchToken)?;
    let interference = Arc::new(FileInterference::of_launch(dir.into(), &launch));
    Ok(Box::new(move |opened| {
        Box::new(ChaosBackend::new(opened, interference))
    }))
}

/// The interference of one node: what the arm file of its process says.
#[derive(Debug, Clone)]
pub struct FileInterference {
    dir: PathBuf,
    launch: String,
    /// The `hold-next` directives (`<method> <n>`) that have held their call.
    spent: Arc<Mutex<BTreeSet<String>>>,
    /// Held while one acknowledgement is written, so that the lines of the ack file are whole.
    saying: Arc<Mutex<()>>,
}

impl FileInterference {
    pub fn of_launch(dir: PathBuf, launch: &str) -> Self {
        Self {
            dir,
            launch: launch.to_owned(),
            spent: Arc::default(),
            saying: Arc::default(),
        }
    }

    /// What each line of the arm file with this `directive` names, in order.
    fn armed_subjects(&self, directive: &str) -> Vec<String> {
        let Ok(armed) = std::fs::read_to_string(arm_file(&self.dir, &self.launch)) else {
            return Vec::new();
        };
        armed
            .split_inclusive('\n')
            .filter_map(|line| line.strip_suffix('\n'))
            .filter_map(|line| {
                let (verb, what) = line.split_once(' ').unwrap_or((line, ""));
                assert!(
                    matches!(
                        verb,
                        "drop" | "hold" | "hold-next" | "pause-next" | "fail-next" | "report"
                    ) && !what.is_empty(),
                    "the chaos arm file holds `{line}`, which is no directive"
                );
                (verb == directive).then(|| what.to_owned())
            })
            .collect()
    }

    fn armed(&self, directive: &str, subject: &str) -> bool {
        self.armed_subjects(directive)
            .iter()
            .any(|armed| armed == subject)
    }

    /// The directive (`<method> <n>`) of the `verb` (`hold-next`, `pause-next`) that holds this call of `method`,
    /// which it then spends.
    fn spends_a_next_call_directive(&self, verb: &str, method: &str) -> Option<String> {
        let armed = self.armed_subjects(verb);
        let verb = format!("{verb} ");
        let mut spent = self.spent.lock().unwrap_or_else(PoisonError::into_inner);
        let next = armed.into_iter().find(|directive| {
            directive
                .split_once(' ')
                .is_some_and(|(armed_method, _number)| armed_method == method)
                && !spent.contains(&format!("{verb}{directive}"))
        })?;
        spent.insert(format!("{verb}{next}"));
        Some(next)
    }

    fn acknowledge(&self, what: &str, subject: &str) {
        let written = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(ack_file(&self.dir, &self.launch))
            .and_then(|mut file| self.say(&mut file, what, subject));
        assert!(
            written.is_ok(),
            "the node cannot say that it interfered: {written:?}"
        );
    }

    /// Writes the line `what subject` to `ack`, which is the ack file opened for appending.
    fn say(&self, ack: &mut impl Write, what: &str, subject: &str) -> std::io::Result<()> {
        let line = format!("{what} {subject}\n");
        let _turn = self.saying.lock().unwrap_or_else(PoisonError::into_inner);
        ack.write_all(line.as_bytes())
    }
}

impl Interference for FileInterference {
    fn delivers(&self, event: &Event) -> bool {
        let kind = kind_of(event);
        let dropped = self.armed("drop", kind);
        if dropped {
            self.acknowledge("dropped", kind);
        }
        !dropped
    }

    fn holds_delivery(&self) -> bool {
        self.armed("hold", "notifications")
    }

    fn held_delivery(&self) {
        self.acknowledge("held", "notifications");
    }

    fn holds_delivery_of_calls(&self) -> bool {
        self.armed("hold", "call-notifications")
    }

    fn held_delivery_of_calls(&self) {
        self.acknowledge("held", "call-notifications");
    }

    fn reached(&self, event: &Event) {
        if let Event::CancelAttempt { attempt, .. } = event
            && self.armed("report", "CancelAttempt")
        {
            self.acknowledge("reached", &format!("CancelAttempt {}", attempt.call_id));
        }
        if matches!(event, Event::Enqueued { .. }) && self.armed("report", "Enqueued") {
            self.acknowledge("reached", "Enqueued");
        }
        if let Event::ContractsChanged { seq } = event
            && self.armed("report", "ContractsChanged")
        {
            self.acknowledge("reached", &format!("ContractsChanged {seq}"));
        }
    }

    fn holds(&self, method: &'static str) -> bool {
        if let Some(directive) = self.spends_a_next_call_directive("hold-next", method) {
            self.acknowledge("held", &directive);
            return true;
        }
        let held = self.armed("hold", method);
        if held {
            self.acknowledge("held", method);
        }
        held
    }

    fn fails(&self, method: &'static str) -> bool {
        let Some(directive) = self.spends_a_next_call_directive("fail-next", method) else {
            return false;
        };
        self.acknowledge("failed", &directive);
        true
    }

    fn pauses(&self, method: &'static str) -> Option<String> {
        let directive = self.spends_a_next_call_directive("pause-next", method)?;
        self.acknowledge("paused", &directive);
        Some(directive)
    }

    fn still_paused(&self, pause: &str) -> bool {
        self.armed("pause-next", pause)
    }

    fn pause_ended(&self) -> Arc<tokio::sync::Notify> {
        pauses_ended()
    }

    fn holds_claims(&self, kind: ExpiryKind) -> bool {
        self.armed("hold", &claim_subject(kind))
    }

    fn lost_claim(&self, kind: ExpiryKind, entries: usize) {
        self.acknowledge("held", &format!("{} {entries}", claim_subject(kind)));
    }
}

/// What a scenario writes and reads about the nodes of its cluster.
#[derive(Debug, Clone)]
pub struct Interventions {
    dir: PathBuf,
    /// The number of the last `hold-next` armed: it survives [`Self::disarm`], so no two armings share one.
    armed_holds: Arc<AtomicU64>,
}

impl Interventions {
    pub fn in_dir(dir: PathBuf) -> Self {
        Self {
            dir,
            armed_holds: Arc::default(),
        }
    }

    /// Has the node of the launch `launch` drop every notification of `kind` (a name of [`kind_of`]) from now on.
    pub fn drop_notifications(&self, launch: &str, kind: &str) -> std::io::Result<()> {
        self.arm(launch, &format!("drop {kind}"))
    }

    /// Has the node of the launch `launch` hold every call of the Backend method `method` from now on: a held
    /// call never answers. [`Self::disarm`] opens the gate.
    pub fn hold(&self, launch: &str, method: &str) -> std::io::Result<()> {
        Self::refuse_an_unknown_method(method)?;
        self.arm(launch, &format!("hold {method}"))
    }

    /// Has the node of the launch `launch` hold the first call of the Backend method `method` that reaches it
    /// after this, and no other: a call that follows it passes. Returns the line the node says when it holds
    /// it, `held <method> <n>`, which no other arming of this value shares. Call it once more for each further
    /// call to hold.
    pub fn hold_next(&self, launch: &str, method: &str) -> std::io::Result<String> {
        Self::refuse_an_unknown_method(method)?;
        let number = self.armed_holds.fetch_add(1, Ordering::Relaxed) + 1;
        self.arm(launch, &format!("hold-next {method} {number}"))?;
        Ok(format!("held {method} {number}"))
    }

    /// Has the node of the launch `launch` hold the consumer of its subscriptions: each takes one notification out
    /// and delivers nothing until [`Self::disarm`], so that the notifications after it pile up in the inbox. The
    /// node says `held notifications` when a subscription holds one back.
    pub fn hold_delivery(&self, launch: &str) -> std::io::Result<()> {
        self.arm(launch, "hold notifications")
    }

    /// Has the node of the launch `launch` hold the consumer of each subscription of a call channel, as
    /// [`Self::hold_delivery`] does that of its node channel, until [`Self::disarm`]: a party of a call on that
    /// node hears nothing of the call. The node says `held call-notifications` when a subscription holds one
    /// back.
    pub fn hold_delivery_of_calls(&self, launch: &str) -> std::io::Result<()> {
        self.arm(launch, "hold call-notifications")
    }

    /// Has the node of the launch `launch` say `reached CancelAttempt <call id>` for each stop notice that
    /// reaches its subscribers.
    pub fn report_cancels(&self, launch: &str) -> std::io::Result<()> {
        self.arm(launch, "report CancelAttempt")
    }

    /// Has the node of the launch `launch` say `reached ContractsChanged <seq>` for each change of the contracts
    /// that reaches any of its subscribers: a notification published after others on one pub/sub connection is
    /// reached only after the hub has read the others, which is how a scenario learns that it has.
    pub fn report_contracts_changed(&self, launch: &str) -> std::io::Result<()> {
        self.arm(launch, "report ContractsChanged")
    }

    /// Has the node of the launch `launch` say `reached Enqueued` each time a subscriber is given the notification
    /// that a call was queued, which a scenario counts to learn that the hub of the node read it: the hub's wake of
    /// that notification is made before anything else the node does with its registrations.
    pub fn report_enqueued(&self, launch: &str) -> std::io::Result<()> {
        self.arm(launch, "report Enqueued")
    }

    /// Has the node of the launch `launch` pause the first call of the Backend method `method` that reaches it
    /// after this, and no other, until [`Self::release_pauses`]: the call then goes on to the Backend. Returns the
    /// line the node says when it pauses the call, `paused <method> <n>`.
    ///
    /// A paused call wakes only when the probe of its node is told, and only a node on a manual clock has a
    /// probe: a pause on any other node is refused, for no release could end it.
    pub fn pause_next(&self, launch: &str, method: &str) -> std::io::Result<String> {
        if method != CLAIM_ANSWER {
            Self::refuse_an_unknown_method(method)?;
        }
        self.probe_port_of(launch)?;
        let number = self.armed_holds.fetch_add(1, Ordering::Relaxed) + 1;
        self.arm(launch, &format!("pause-next {method} {number}"))?;
        Ok(format!("paused {method} {number}"))
    }

    /// Has the node of the launch `launch` fail the first call of the Backend method `method` that reaches it
    /// after this, and no other, without the call reaching the Backend: a call that follows it passes. Returns
    /// the line the node says when it fails the call, `failed <method> <n>`.
    pub fn fail_next(&self, launch: &str, method: &str) -> std::io::Result<String> {
        Self::refuse_an_unknown_method(method)?;
        let number = self.armed_holds.fetch_add(1, Ordering::Relaxed) + 1;
        self.arm(launch, &format!("fail-next {method} {number}"))?;
        Ok(format!("failed {method} {number}"))
    }

    /// Ends every pause of the node of the launch `launch` and no other directive.
    ///
    /// The paused calls of the node notice it when the probe of the node, which this tells after the arm file is
    /// rewritten, notifies them. A pause the arm file holds on a node with no probe is an error: nothing can wake
    /// the call it paused.
    pub fn release_pauses(&self, launch: &str) -> std::io::Result<()> {
        let removed = self.without_directives(launch, |line| line.starts_with("pause-next "))?;
        self.tell_the_probe_of(launch, removed)
    }

    /// Ends the one pause that said `acknowledgement` (the line [`Self::pause_next`] returned) and no other, so
    /// that the call it held goes on while the pauses armed after it still hold theirs. A pause that is not armed
    /// has nothing to release.
    pub fn release_pause(&self, launch: &str, acknowledgement: &str) -> std::io::Result<()> {
        let Some(pause) = acknowledgement.strip_prefix("paused ") else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("`{acknowledgement}` is no line a pause says"),
            ));
        };
        let directive = format!("pause-next {pause}\n");
        let removed = self.without_directives(launch, |line| line == directive)?;
        self.tell_the_probe_of(launch, removed)
    }

    /// Tells the probe of `launch` that pauses ended. `pauses_ended` says that the arm file held a pause that is
    /// gone now; a node with no probe has none to tell, which is no failure unless a pause was ended.
    fn tell_the_probe_of(&self, launch: &str, pauses_ended: bool) -> std::io::Result<()> {
        let file = ClockFile::at(self.dir.join(CLOCK_FILE_NAME));
        match file.probe_port(launch).map_err(std::io::Error::other)? {
            Some(port) => probe::tell_pauses_ended(port).map_err(std::io::Error::other),
            None if pauses_ended => self.probe_port_of(launch).map(|_port| ()),
            None => Ok(()),
        }
    }

    /// The port of the probe of `launch`, or the refusal that the node has none.
    fn probe_port_of(&self, launch: &str) -> std::io::Result<u16> {
        ClockFile::at(self.dir.join(CLOCK_FILE_NAME))
            .probe_port(launch)
            .map_err(std::io::Error::other)?
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    format!(
                        "the node of the launch {launch} has no probe, which is the only way a paused call is woken: run it on a manual clock"
                    ),
                )
            })
    }

    /// Ends the hold of the delivery of the node of the launch `launch` and no other directive, and the node
    /// delivers what its subscriptions kept.
    pub fn release_delivery(&self, launch: &str) -> std::io::Result<()> {
        self.without_directives(launch, |line| line == "hold notifications\n")
            .map(|_removed| ())
    }

    /// Rewrites the arm file of `launch` without the lines `removed` names, whole, so that a node that reads it
    /// never sees half a line.
    /// Whether it removed any.
    fn without_directives(
        &self,
        launch: &str,
        removed: impl Fn(&str) -> bool,
    ) -> std::io::Result<bool> {
        let armed = arm_file(&self.dir, launch);
        let directives = match std::fs::read_to_string(&armed) {
            Ok(directives) => directives,
            Err(absent) if absent.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(unreadable) => return Err(unreadable),
        };
        let kept: String = directives
            .split_inclusive('\n')
            .filter(|line| !removed(line))
            .collect();
        let anything_removed = kept.len() != directives.len();
        let writing = armed.with_extension("arm.writing");
        std::fs::write(&writing, kept)?;
        std::fs::rename(writing, armed)?;
        Ok(anything_removed)
    }

    /// A method the Backend does not have would be armed and never applied, so it is refused.
    fn refuse_an_unknown_method(method: &str) -> std::io::Result<()> {
        if HOLDABLE_METHODS.contains(&method) {
            return Ok(());
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("the Backend has no method `{method}`, so the node can hold no call of it"),
        ))
    }

    /// Has the node of the launch `launch` lose the answer of the first claim of every id of reaper claims of
    /// `kind` that returns entries, once the Backend applied it, and hold back the repeats of that id, which
    /// answer `NotExecuted`, until [`Self::disarm`]. The node says `held claim_expired:<kind> <n>`
    /// for each claim it lost, `n` being the entries it returned.
    pub fn hold_claims(&self, launch: &str, kind: ExpiryKind) -> std::io::Result<()> {
        self.arm(launch, &format!("hold {}", claim_subject(kind)))
    }

    /// Ends every interference of the node of the launch `launch`, and wakes the calls it had paused by telling
    /// its probe, as [`Self::release_pauses`] does.
    pub fn disarm(&self, launch: &str) -> std::io::Result<()> {
        let armed = arm_file(&self.dir, launch);
        let held_a_pause = match std::fs::read_to_string(&armed) {
            Ok(directives) => directives
                .lines()
                .any(|line| line.starts_with("pause-next ")),
            Err(absent) if absent.kind() == std::io::ErrorKind::NotFound => false,
            Err(unreadable) => return Err(unreadable),
        };
        match std::fs::remove_file(&armed) {
            Err(gone) if gone.kind() == std::io::ErrorKind::NotFound => {}
            Err(unremovable) => return Err(unremovable),
            Ok(()) => {}
        }
        if held_a_pause {
            self.tell_the_probe_of(launch, true)
        } else {
            Ok(())
        }
    }

    /// Adds `directive` to the arm file of `launch` by writing the whole file under another name and renaming it, so
    /// that a node reading the file never sees half a line.
    fn arm(&self, launch: &str, directive: &str) -> std::io::Result<()> {
        let armed = arm_file(&self.dir, launch);
        let mut directives = match std::fs::read_to_string(&armed) {
            Ok(directives) => directives,
            Err(absent) if absent.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(unreadable) => return Err(unreadable),
        };
        directives.push_str(directive);
        directives.push('\n');
        let writing = armed.with_extension("arm.writing");
        std::fs::write(&writing, directives)?;
        std::fs::rename(writing, armed)
    }

    /// What the node of the launch `launch` has said it did, in order, one line each.
    pub fn acknowledged(&self, launch: &str) -> std::io::Result<Vec<String>> {
        match std::fs::read_to_string(ack_file(&self.dir, launch)) {
            Ok(said) => Ok(said.lines().map(str::to_owned).collect()),
            Err(gone) if gone.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(unreadable) => Err(unreadable),
        }
    }

    /// Waits until the node of the launch `launch` has said `line` at least `times` times.
    pub async fn until_acknowledged_times(
        &self,
        launch: &str,
        line: &str,
        times: usize,
    ) -> Result<(), NotAcknowledged> {
        until("the node saying what it interfered with", GRACE, || async {
            self.acknowledged(launch)
                .ok()
                .filter(|said| said.iter().filter(|said| *said == line).count() >= times)
                .map(|_said| ())
        })
        .await
        .map_err(|stalled| NotAcknowledged {
            stalled,
            said: self.acknowledged(launch).unwrap_or_default(),
        })
    }

    /// Waits until the node of the launch `launch` has said `line` (`dropped CallChanged`, `held dispatch`).
    pub async fn until_acknowledged(
        &self,
        launch: &str,
        line: &str,
    ) -> Result<(), NotAcknowledged> {
        until("the node saying what it interfered with", GRACE, || async {
            self.acknowledged(launch)
                .ok()
                .filter(|said| said.iter().any(|said| said == line))
                .map(|_said| ())
        })
        .await
        .map_err(|stalled| NotAcknowledged {
            stalled,
            said: self.acknowledged(launch).unwrap_or_default(),
        })
    }
}

/// How many of the latest lines of the ack file a stall shows.
const SHOWN_ACKNOWLEDGEMENTS: usize = 20;

/// The node did not say the line a scenario waited for within the bound; the stall shows what it did say.
pub struct NotAcknowledged {
    stalled: Stalled,
    said: Vec<String>,
}

impl NotAcknowledged {
    fn report(&self) -> String {
        let left_out = self.said.len().saturating_sub(SHOWN_ACKNOWLEDGEMENTS);
        let mut shown = Vec::new();
        if left_out > 0 {
            shown.push(format!("({left_out} earlier lines left out)"));
        }
        shown.extend(self.said.iter().skip(left_out).cloned());
        if shown.is_empty() {
            return "; the ack file of the node held no line".to_owned();
        }
        format!("; the ack file of the node held:\n  {}", shown.join("\n  "))
    }
}

impl std::fmt::Display for NotAcknowledged {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}{}", self.stalled, self.report())
    }
}

impl std::fmt::Debug for NotAcknowledged {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{:?}{}", self.stalled, self.report())
    }
}

impl std::error::Error for NotAcknowledged {}

#[cfg(test)]
#[path = "interference_test.rs"]
mod interference_test;
