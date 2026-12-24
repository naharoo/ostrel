use ostrel_backend::types::{
    BranchTarget, CollectRule, DispatchSpec, InstancePreference, Moved, QueueGroup,
    Target, Transition, check_time_range,
};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::{Branch, CallId, GroupName};
use ostrel_values::Ts;
use postgres_types::Type;

use crate::backend::PostgresBackend;
use crate::call_record::call_state;
use crate::functions::{column, only_row, unexpected};
use crate::ttl::ttl_micros;
use crate::waiting::{call_move, made};

/// Why a dispatch cannot apply to a call, whatever the call and its state.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum DispatchError {
    #[error(
        "a Collect Policy goes with a Broadcast target only: call {call_id} is dispatched to one group"
    )]
    Collect { call_id: CallId },
    #[error("a Broadcast of call {call_id} needs a Collect Policy")]
    NoCollect { call_id: CallId },
    #[error("a Broadcast of call {call_id} has no group")]
    NoGroups { call_id: CallId },
    #[error("a Broadcast of call {call_id} names group {group} twice")]
    RepeatedGroup { call_id: CallId, group: GroupName },
    #[error("a quorum of {quorum} cannot be reached by the {branches} branches of call {call_id}")]
    QuorumAboveBranches {
        call_id: CallId,
        quorum: u32,
        branches: usize,
    },
    #[error("branch {branch} of call {call_id} is retried in group {group}, not its own")]
    BranchOfOtherGroup {
        call_id: CallId,
        branch: Branch,
        group: GroupName,
    },
    #[error(
        "the queue expiry {queue_expires_at} of call {call_id} is beyond the backend time range"
    )]
    QueueExpiryBeyondRange {
        call_id: CallId,
        queue_expires_at: Ts,
    },
    #[error(
        "a Broadcast of call {call_id} dispatches to every group and takes no instance preference"
    )]
    PreferenceOnBroadcast { call_id: CallId },
}

impl From<DispatchError> for BackendError {
    fn from(error: DispatchError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

/// What a dispatch asks of a call: one group's queue or the unassigned queue, a branch per group, or one branch.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Mode {
    One,
    Every {
        branches: Vec<BranchTarget>,
        collect: String,
    },
    Branch {
        branch: Branch,
    },
}

/// The dispatch of a call's attempt, or of a Broadcast's branches, into queues.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Dispatching {
    call_id: CallId,
    group: QueueGroup,
    allowed_groups: Option<Vec<String>>,
    attempt: i32,
    queue_expires_at: i64,
    avoid_session: String,
    prefer_labels: Option<Vec<String>>,
    prefer_wait: Option<i64>,
    span_id: String,
    mode: Mode,
}

/// A call state the stored call is dispatched from or to.
fn attempt_number(spec: &DispatchSpec) -> Result<i32> {
    i32::try_from(spec.attempt.get()).map_err(|_beyond| unexpected("dispatch_call", "an attempt number in range"))
}

impl Dispatching {
    /// Checked before the call is looked up: what is wrong with a dispatch whatever the call it is for.
    pub(crate) fn new(call_id: CallId, spec: &DispatchSpec) -> Result<Self> {
        if check_time_range(spec.queue_expires_at).is_err() {
            return Err(DispatchError::QueueExpiryBeyondRange {
                call_id,
                queue_expires_at: spec.queue_expires_at,
            }
            .into());
        }
        let prefer_wait = match &spec.prefer {
            Some(prefer) => {
                prefer.check_wait()?;
                Some(ttl_micros(prefer.wait, "dispatch_call")?)
            }
            None => None,
        };
        let to_every_group = match &spec.target {
            Target::Broadcast { .. } => true,
            Target::Group { branch, .. } => *branch != Branch::Unicast,
            Target::Unassigned { .. } => false,
        };
        if spec.prefer.is_some() && to_every_group {
            return Err(DispatchError::PreferenceOnBroadcast { call_id }.into());
        }
        if spec.collect.is_some() && !matches!(spec.target, Target::Broadcast { .. }) {
            return Err(DispatchError::Collect { call_id }.into());
        }
        let (group, allowed_groups, span_id, mode) = target_of(call_id, spec)?;
        Ok(Self {
            call_id,
            group,
            allowed_groups,
            attempt: attempt_number(spec)?,
            queue_expires_at: spec.queue_expires_at.unix_micros(),
            avoid_session: spec
                .avoid_session
                .as_ref()
                .map_or_else(String::new, ToString::to_string),
            prefer_labels: spec
                .prefer
                .as_ref()
                .filter(|prefer| !prefer.labels.is_empty())
                .map(flat_labels),
            prefer_wait,
            span_id,
            mode,
        })
    }

    /// Whether this is the dispatch of a unicast call to the queue of one group, which is the only dispatch a
    /// step of dispatch-and-claim makes.
    pub(crate) fn is_to_one_group(&self) -> bool {
        matches!(self.mode, Mode::One) && matches!(self.group, QueueGroup::Group(_))
    }

    pub(crate) fn group(&self) -> &QueueGroup {
        &self.group
    }

    pub(crate) fn attempt(&self) -> i32 {
        self.attempt
    }

    pub(crate) fn queue_expires_at(&self) -> i64 {
        self.queue_expires_at
    }

    pub(crate) fn avoid_session(&self) -> &str {
        &self.avoid_session
    }

    pub(crate) fn span_id(&self) -> &str {
        &self.span_id
    }

    pub(crate) fn prefer_labels(&self) -> Option<&Vec<String>> {
        self.prefer_labels.as_ref()
    }

    pub(crate) fn prefer_wait(&self) -> Option<i64> {
        self.prefer_wait
    }

    pub(crate) async fn run(&self, backend: &PostgresBackend) -> Result<Transition> {
        let function = "dispatch_call";
        let call_id = self.call_id.to_string();
        let (branch, mode, names, spans, collect) = match &self.mode {
            Mode::One => (String::new(), "one", Vec::new(), Vec::new(), None),
            Mode::Branch { branch } => (branch.to_string(), "branch", Vec::new(), Vec::new(), None),
            Mode::Every { branches, collect } => (
                String::new(),
                "broadcast",
                branches.iter().map(|branch| branch.group.to_string()).collect(),
                branches.iter().map(|branch| branch.span_id.to_string()).collect(),
                Some(collect.clone()),
            ),
        };
        let group = self.group.to_string();
        let rows = backend
            .mutate(
                function,
                &[
                    (&call_id, Type::TEXT),
                    (&branch, Type::TEXT),
                    (&group, Type::TEXT),
                    (&self.attempt, Type::INT4),
                    (&self.queue_expires_at, Type::INT8),
                    (&self.avoid_session, Type::TEXT),
                    (&self.allowed_groups, Type::TEXT_ARRAY),
                    (&mode, Type::TEXT),
                    (&self.span_id, Type::TEXT),
                    (&self.prefer_labels, Type::TEXT_ARRAY),
                    (&self.prefer_wait, Type::INT8),
                    (&names, Type::TEXT_ARRAY),
                    (&spans, Type::TEXT_ARRAY),
                    (&collect, Type::TEXT),
                ],
            )
            .await?;
        let row = only_row(&rows, function)?;
        match column::<String>(row, 0)?.as_str() {
            "stale" => Ok(Transition::Stale),
            "invalid" => Err(BackendError::Invalid {
                detail: column(row, 9)?,
            }),
            "applied" => {
                let left = call_state(&column::<String>(row, 2)?, function)?;
                let entered = call_state(&column::<String>(row, 3)?, function)?;
                Ok(Transition::Applied(Moved {
                    made: made(&column::<String>(row, 1)?, function)?,
                    call: call_move(row, 4, left, entered, function)?,
                    attempts: Vec::new(),
                }))
            }
            _ => Err(unexpected(function, "a known outcome")),
        }
    }
}

/// The queue group, the groups that may claim from it, the span id and the mode a target comes down to.
fn target_of(
    call_id: CallId,
    spec: &DispatchSpec,
) -> Result<(QueueGroup, Option<Vec<String>>, String, Mode)> {
    Ok(match &spec.target {
            Target::Group {
                branch: Branch::Unicast,
                group,
                span_id,
            } => (
                QueueGroup::Group(group.clone()),
                None,
                span_id.to_string(),
                Mode::One,
            ),
            Target::Group {
                branch,
                group,
                span_id,
            } => {
                if *branch != Branch::Group(group.clone()) {
                    return Err(DispatchError::BranchOfOtherGroup {
                        call_id,
                        branch: branch.clone(),
                        group: group.clone(),
                    }
                    .into());
                }
                (
                    QueueGroup::Group(group.clone()),
                    None,
                    span_id.to_string(),
                    Mode::Branch {
                        branch: branch.clone(),
                    },
                )
            }
            Target::Broadcast { branches } => {
                let collect = every_group(call_id, branches, spec.collect)?;
                (
                    QueueGroup::Unassigned,
                    None,
                    String::new(),
                    Mode::Every {
                        branches: branches.clone(),
                        collect,
                    },
                )
            }
            Target::Unassigned {
                allowed_groups,
                span_id,
            } => (
                QueueGroup::Unassigned,
                allowed_groups
                    .as_ref()
                    .map(|groups| groups.iter().map(ToString::to_string).collect()),
                span_id.to_string(),
                Mode::One,
            ),
        })
}

/// The Collect Policy as the text the function stores, after the groups of a Broadcast and the policy are checked.
fn every_group(
    call_id: CallId,
    branches: &[BranchTarget],
    collect: Option<CollectRule>,
) -> Result<String> {
    let rule = collect.ok_or(DispatchError::NoCollect { call_id })?;
    if branches.is_empty() {
        return Err(DispatchError::NoGroups { call_id }.into());
    }
    for (index, target) in branches.iter().enumerate() {
        if branches
            .get(..index)
            .is_some_and(|earlier| earlier.iter().any(|other| other.group == target.group))
        {
            return Err(DispatchError::RepeatedGroup {
                call_id,
                group: target.group.clone(),
            }
            .into());
        }
    }
    Ok(match rule {
        CollectRule::All => "ALL".to_owned(),
        CollectRule::FirstOk => "FIRST_OK".to_owned(),
        CollectRule::Quorum(quorum) => {
            if usize::try_from(quorum.get()).map_or(true, |quorum| quorum > branches.len()) {
                return Err(DispatchError::QuorumAboveBranches {
                    call_id,
                    quorum: quorum.get(),
                    branches: branches.len(),
                }
                .into());
            }
            format!("QUORUM:{}", quorum.get())
        }
    })
}

/// The labels of a preference as the flat list of names and values the functions store.
fn flat_labels(prefer: &InstancePreference) -> Vec<String> {
    prefer
        .labels
        .iter()
        .flat_map(|(name, value)| [name.clone(), value.clone()])
        .collect()
}

impl PostgresBackend {
    pub(crate) async fn dispatch_to_queues(
        &self,
        call_id: &CallId,
        spec: &DispatchSpec,
    ) -> Result<Transition> {
        Dispatching::new(*call_id, spec)?.run(self).await
    }
}

