use ostrel_backend::types::{
    BranchTarget, CollectRule, DispatchSpec, InstancePreference, QueueGroup, SessionId, SpanId,
    Target, Transition,
};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, CallId, GroupName};
use ostrel_values::Ts;
use redis::Value;

use crate::moved::moved;
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};
use crate::ttl::{TtlError, is_within_time_range};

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
    #[error("the instance preference of call {call_id} cannot wait: {source}")]
    PreferenceWait { call_id: CallId, source: TtlError },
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
    One {
        span_id: SpanId,
    },
    Every {
        branches: Vec<BranchTarget>,
        collect: String,
    },
    Branch {
        branch: Branch,
        span_id: SpanId,
    },
}

/// The dispatch of a call's attempt, or of a Broadcast's branches, into queues.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Dispatching {
    call_id: CallId,
    group: QueueGroup,
    /// The groups that may claim from the unassigned queue, as JSON; empty when any may.
    allowed_groups: String,
    attempt: AttemptNumber,
    queue_expires_at: Ts,
    /// The Session of the previous attempt, which may not claim the invocation for a second.
    avoid_session: Option<SessionId>,
    /// The labels an invocation prefers its claimer to carry as a flat JSON list of names and values, and how long a
    /// claimer without them is kept from it, in microseconds; empty and zero for no preference.
    prefer_labels: String,
    prefer_wait: u64,
    mode: Mode,
}

impl Dispatching {
    /// Checked before the call is looked up: what is wrong with a dispatch whatever the call it is for.
    pub(crate) fn new(call_id: CallId, spec: &DispatchSpec) -> Result<Self, DispatchError> {
        if !is_within_time_range(spec.queue_expires_at) {
            return Err(DispatchError::QueueExpiryBeyondRange {
                call_id,
                queue_expires_at: spec.queue_expires_at,
            });
        }
        if let Some(prefer) = &spec.prefer {
            prefer
                .check_wait()
                .map_err(|source| DispatchError::PreferenceWait { call_id, source })?;
        }
        let to_every_group = match &spec.target {
            Target::Broadcast { .. } => true,
            Target::Group { branch, .. } => *branch != Branch::Unicast,
            Target::Unassigned { .. } => false,
        };
        if spec.prefer.is_some() && to_every_group {
            return Err(DispatchError::PreferenceOnBroadcast { call_id });
        }
        if spec.collect.is_some() && !matches!(spec.target, Target::Broadcast { .. }) {
            return Err(DispatchError::Collect { call_id });
        }
        let (group, allowed_groups, mode) = match &spec.target {
            Target::Group {
                branch: Branch::Unicast,
                group,
                span_id,
            } => (
                QueueGroup::Group(group.clone()),
                String::new(),
                Mode::One { span_id: *span_id },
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
                    });
                }
                (
                    QueueGroup::Group(group.clone()),
                    String::new(),
                    Mode::Branch {
                        branch: branch.clone(),
                        span_id: *span_id,
                    },
                )
            }
            Target::Broadcast { branches } => {
                let groups: Vec<GroupName> =
                    branches.iter().map(|branch| branch.group.clone()).collect();
                let groups = &groups;
                let collect = every_group(call_id, groups, spec.collect)?;
                (
                    QueueGroup::Unassigned,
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
                    .as_deref()
                    .map_or_else(String::new, encode_groups),
                Mode::One { span_id: *span_id },
            ),
        };
        Ok(Self {
            call_id,
            group,
            allowed_groups,
            attempt: spec.attempt,
            queue_expires_at: spec.queue_expires_at,
            avoid_session: spec.avoid_session.clone(),
            prefer_labels: spec
                .prefer
                .as_ref()
                .filter(|prefer| !prefer.labels.is_empty())
                .map_or_else(String::new, encode_labels),
            prefer_wait: spec.prefer.as_ref().map_or(0, |prefer| {
                u64::try_from(prefer.wait.as_micros()).unwrap_or(u64::MAX)
            }),
            mode,
        })
    }

    /// Whether this is the dispatch of a unicast call to the queue of one group, which is the only dispatch a
    /// step of dispatch-and-claim makes.
    pub(crate) fn is_to_one_group(&self) -> bool {
        matches!(self.mode, Mode::One { .. }) && matches!(self.group, QueueGroup::Group(_))
    }

    pub(crate) fn args(&self) -> ScriptArgs {
        let branch = match &self.mode {
            Mode::Branch { branch, .. } => branch.clone(),
            Mode::One { .. } | Mode::Every { .. } => Branch::Unicast,
        };
        let args = ScriptArgs::new()
            .text(self.call_id)
            .text(branch)
            .text(&self.group)
            .text(self.attempt)
            .text(self.queue_expires_at)
            .text(
                self.avoid_session
                    .as_ref()
                    .map_or(String::new(), ToString::to_string),
            )
            .text(&self.allowed_groups);
        match &self.mode {
            Mode::One { span_id } => args
                .text("one")
                .text("")
                .text(span_id)
                .text(&self.prefer_labels)
                .text(self.prefer_wait),
            Mode::Branch { span_id, .. } => args.text("branch").text("").text(span_id),
            Mode::Every { branches, collect } => {
                let named = branches.iter().fold(
                    args.text("broadcast").text(collect).text(branches.len()),
                    |args, branch| args.text(&branch.group),
                );
                branches
                    .iter()
                    .fold(named, |args, branch| args.text(branch.span_id))
            }
        }
    }

    pub(crate) fn transition(&self, reply: Value) -> Result<Transition> {
        let mut reply = Fields::new(ScriptName::Dispatch, reply)?;
        let tag = reply.text()?;
        let transition = match tag.as_str() {
            "applied" => Transition::Applied(moved(&mut reply, self.call_id)?),
            "stale" => Transition::Stale,
            "invalid" => {
                let detail = reply.text()?;
                reply.finish()?;
                return Err(BackendError::Invalid { detail });
            }
            _ => return Err(reply.unknown_tag(&tag)),
        };
        reply.finish()?;
        Ok(transition)
    }
}

/// The Collect Policy as the JSON the script stores, after the groups of a Broadcast and the policy are checked.
fn every_group(
    call_id: CallId,
    groups: &[GroupName],
    collect: Option<CollectRule>,
) -> Result<String, DispatchError> {
    let rule = collect.ok_or(DispatchError::NoCollect { call_id })?;
    if groups.is_empty() {
        return Err(DispatchError::NoGroups { call_id });
    }
    for (index, group) in groups.iter().enumerate() {
        if groups
            .get(..index)
            .is_some_and(|earlier| earlier.contains(group))
        {
            return Err(DispatchError::RepeatedGroup {
                call_id,
                group: group.clone(),
            });
        }
    }
    Ok(match rule {
        CollectRule::All => r#"{"kind":"ALL"}"#.to_owned(),
        CollectRule::FirstOk => r#"{"kind":"FIRST_OK"}"#.to_owned(),
        CollectRule::Quorum(quorum) => {
            if usize::try_from(quorum.get()).map_or(true, |quorum| quorum > groups.len()) {
                return Err(DispatchError::QuorumAboveBranches {
                    call_id,
                    quorum: quorum.get(),
                    branches: groups.len(),
                });
            }
            format!(r#"{{"kind":"QUORUM","n":{}}}"#, quorum.get())
        }
    })
}

/// The groups as the JSON list the script reads, which is never empty text, so that a list of no group stays a list.
fn encode_labels(prefer: &InstancePreference) -> String {
    serde_json::Value::from(
        prefer
            .labels
            .iter()
            .flat_map(|(name, value)| [name.clone(), value.clone()])
            .collect::<Vec<_>>(),
    )
    .to_string()
}

fn encode_groups(groups: &[GroupName]) -> String {
    serde_json::Value::from(groups.iter().map(ToString::to_string).collect::<Vec<_>>()).to_string()
}

#[cfg(test)]
#[path = "dispatch_test.rs"]
mod dispatch_test;
