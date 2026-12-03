use std::fmt;

use ostrel_proto::identifiers::{AttemptRef, Branch, CallId, NodeId};

use super::opaque_id::ExpiryId;

/// The kinds of expiry entry: things whose expiry must cause an action, each handled by its own reaper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ExpiryKind {
    NodeLease,
    Dispatch,
    AttemptLease,
    AttemptTimeout,
    Progress,
    StopGrace,
    Queue,
    Wait,
    RetryDue,
    CallDeadline,
    StreamIdle,
}

impl ExpiryKind {
    pub const ALL: [Self; 11] = [
        Self::NodeLease,
        Self::Dispatch,
        Self::AttemptLease,
        Self::AttemptTimeout,
        Self::Progress,
        Self::StopGrace,
        Self::Queue,
        Self::Wait,
        Self::RetryDue,
        Self::CallDeadline,
        Self::StreamIdle,
    ];

    /// The stable name of the kind, as used in expiry index keys and the `kind` metric label.
    pub fn name(self) -> &'static str {
        match self {
            Self::NodeLease => "NodeLease",
            Self::Dispatch => "Dispatch",
            Self::AttemptLease => "AttemptLease",
            Self::AttemptTimeout => "AttemptTimeout",
            Self::Progress => "Progress",
            Self::StopGrace => "StopGrace",
            Self::Queue => "Queue",
            Self::Wait => "Wait",
            Self::RetryDue => "RetryDue",
            Self::CallDeadline => "CallDeadline",
            Self::StreamIdle => "StreamIdle",
        }
    }

    /// What an entry of this kind is about. A `Queue` entry expires an invocation, which is identified by the
    /// attempt it delivers.
    pub fn subject_kind(self) -> ExpirySubjectKind {
        match self {
            Self::NodeLease => ExpirySubjectKind::Node,
            Self::Dispatch | Self::Wait | Self::CallDeadline | Self::StreamIdle => {
                ExpirySubjectKind::Call
            }
            Self::RetryDue => ExpirySubjectKind::Branch,
            Self::AttemptLease
            | Self::AttemptTimeout
            | Self::Progress
            | Self::StopGrace
            | Self::Queue => ExpirySubjectKind::Attempt,
        }
    }
}

impl fmt::Display for ExpiryKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// What an expiry entry is about. A unicast call's only branch is [`Branch::Unicast`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ExpirySubject {
    Node(NodeId),
    Call(CallId),
    Branch { call_id: CallId, branch: Branch },
    Attempt(AttemptRef),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExpirySubjectKind {
    Node,
    Call,
    Branch,
    Attempt,
}

impl ExpirySubject {
    pub fn kind(&self) -> ExpirySubjectKind {
        match self {
            Self::Node(_) => ExpirySubjectKind::Node,
            Self::Call(_) => ExpirySubjectKind::Call,
            Self::Branch { .. } => ExpirySubjectKind::Branch,
            Self::Attempt(_) => ExpirySubjectKind::Attempt,
        }
    }
}

/// A due expiry entry claimed by a reaper. Its subject always matches its kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expired {
    id: ExpiryId,
    kind: ExpiryKind,
    subject: ExpirySubject,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ExpiredError {
    #[error("a {kind} expiry entry is about a {expected:?}, not a {found:?}")]
    SubjectMismatch {
        kind: ExpiryKind,
        expected: ExpirySubjectKind,
        found: ExpirySubjectKind,
    },
}

impl Expired {
    pub fn new(
        id: ExpiryId,
        kind: ExpiryKind,
        subject: ExpirySubject,
    ) -> Result<Self, ExpiredError> {
        let expected = kind.subject_kind();
        let found = subject.kind();
        if expected != found {
            return Err(ExpiredError::SubjectMismatch {
                kind,
                expected,
                found,
            });
        }
        Ok(Self { id, kind, subject })
    }

    pub fn id(&self) -> &ExpiryId {
        &self.id
    }

    pub fn kind(&self) -> ExpiryKind {
        self.kind
    }

    pub fn subject(&self) -> &ExpirySubject {
        &self.subject
    }
}

/// The record families a sweeper deletes once they are past their `expires_at`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SweepKind {
    Calls,
    Results,
    Dedup,
    Streams,
    Registrations,
    Nodes,
    Revisions,
    Deks,
    Audit,
    Quotas,
}

impl SweepKind {
    pub const ALL: [Self; 10] = [
        Self::Calls,
        Self::Results,
        Self::Dedup,
        Self::Streams,
        Self::Registrations,
        Self::Nodes,
        Self::Revisions,
        Self::Deks,
        Self::Audit,
        Self::Quotas,
    ];
}

#[cfg(test)]
#[path = "expiry_test.rs"]
mod expiry_test;
