//! What a responder asks the node to register it for, checked against the handlers it has before anything is
//! sent: a responder can only narrow what a node sends it, never change what a contract means.

use std::collections::BTreeSet;
use std::time::Duration;

use ostrel_gateway_proto::canonical_descriptor_set::ContentHash;
use ostrel_gateway_proto::identifiers::{
    ContractPackage, GroupName, GroupNameError, OpId, OpIdError, RegId,
};
use ostrel_gateway_proto::ostrel::gateway::v1 as wire;

use crate::responder::credits::{Capacity, CapacityError};
use crate::responder::handlers::Handlers;
use crate::responder::labels::{InstanceLabels, InstanceLabelsError};

/// The reference a responder correlates the answer to its registration by.
pub(crate) const REG_REF: &str = "registration";

/// How long a draining responder waits for its handlers unless told otherwise.
pub(crate) const DEFAULT_DRAIN_TIMEOUT: Duration = Duration::from_secs(30);

/// What the builder of a responder was given, before any of it is checked.
#[derive(Debug, Clone)]
pub(crate) struct Draft {
    pub(crate) group: Option<String>,
    pub(crate) only: Option<Vec<String>>,
    pub(crate) capacity: Option<u32>,
    pub(crate) drain_timeout: Duration,
    pub(crate) labels: Vec<(String, String)>,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            group: None,
            only: None,
            capacity: None,
            drain_timeout: DEFAULT_DRAIN_TIMEOUT,
            labels: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RegistrationError {
    /// A fault of one registration of a responder that declares several.
    #[error("registration {position}{}: {source}", in_group(group.as_deref()))]
    InRegistration {
        /// The place of the registration among those declared, counted from one.
        position: usize,
        /// The group it names, when it names one.
        group: Option<String>,
        source: Box<RegistrationError>,
    },
    #[error("a responder serves in a group, and none was named")]
    GroupMissing,
    #[error("`{group}` is no group name: {source}")]
    Group {
        group: String,
        source: GroupNameError,
    },
    #[error("a responder needs a capacity, and none was set")]
    CapacityMissing,
    #[error("the capacity is no capacity: {0}")]
    Capacity(CapacityError),
    #[error("`only` names no op")]
    OpsEmpty,
    #[error("`{op}` is no op id: {source}")]
    OpUnreadable { op: String, source: OpIdError },
    #[error("the handlers serve no op `{op}`")]
    OpNotHandled { op: OpId },
    #[error("`only` names the op `{op}` twice")]
    OpListedTwice { op: OpId },
    #[error(transparent)]
    Labels(#[from] InstanceLabelsError),
    #[error(
        "the contract `{contract}` is registered twice in the group `{group}`, by registrations {first} and {second}"
    )]
    RegistrationRepeated {
        contract: ContractPackage,
        group: GroupName,
        /// The place of the earlier registration among those declared, counted from one.
        first: usize,
        /// The place of the later one.
        second: usize,
    },
    #[error("the ops of one registration belong to two contracts, `{first}` and `{other}`")]
    OpsOfTwoContracts {
        first: ContractPackage,
        other: ContractPackage,
    },
}

fn in_group(group: Option<&str>) -> String {
    group.map_or_else(String::new, |group| format!(" (group `{group}`)"))
}

/// The registration of a responder: the ops it serves in its group, how many invocations it takes on at once,
/// and what it says about itself.
#[derive(Debug, Clone)]
pub(crate) struct Registration {
    contract: ContractPackage,
    group: GroupName,
    ops: Vec<OpId>,
    capacity: Capacity,
    labels: InstanceLabels,
    drain_timeout: Duration,
    descriptor_set: &'static [u8],
    content_hash: ContentHash,
}

impl Registration {
    pub(crate) fn of(draft: Draft, handlers: &Handlers) -> Result<Self, RegistrationError> {
        let named = draft.group.ok_or(RegistrationError::GroupMissing)?;
        let group = named.parse().map_err(|source| RegistrationError::Group {
            group: named.clone(),
            source,
        })?;
        let capacity = Capacity::new(draft.capacity.ok_or(RegistrationError::CapacityMissing)?)
            .map_err(RegistrationError::Capacity)?;
        let ops = match draft.only {
            None => handlers.ops().cloned().collect(),
            Some(only) => narrowed(only, handlers)?,
        };
        let contract = ops
            .first()
            .map(|op| op.package().clone())
            .ok_or(RegistrationError::OpsEmpty)?;
        if let Some(other) = ops
            .iter()
            .map(OpId::package)
            .find(|package| **package != contract)
        {
            return Err(RegistrationError::OpsOfTwoContracts {
                first: contract,
                other: other.clone(),
            });
        }
        Ok(Self {
            contract,
            group,
            ops,
            capacity,
            labels: InstanceLabels::declared(draft.labels)?,
            drain_timeout: draft.drain_timeout,
            descriptor_set: handlers.descriptor_set(),
            content_hash: handlers.content_hash().clone(),
        })
    }

    pub(crate) fn contract(&self) -> &ContractPackage {
        &self.contract
    }

    pub(crate) fn group(&self) -> &GroupName {
        &self.group
    }

    /// The ops the responder serves, in op id order.
    pub(crate) fn ops(&self) -> &[OpId] {
        &self.ops
    }

    pub(crate) fn capacity(&self) -> Capacity {
        self.capacity
    }

    #[cfg(test)]
    pub(crate) fn labels(&self) -> &InstanceLabels {
        &self.labels
    }

    pub(crate) fn drain_timeout(&self) -> Duration {
        self.drain_timeout
    }

    /// The `Register` frame, which names the registration by `reg_id` when a resume keeps it.
    pub(crate) fn to_wire(&self, reg_id: Option<RegId>) -> wire::Register {
        wire::Register {
            reg_ref: REG_REF.to_owned(),
            reg_id: reg_id.map_or_else(String::new, |reg_id| reg_id.to_string()),
            group: self.group.to_string(),
            ops: self.ops.iter().map(ToString::to_string).collect(),
            capacity: self.capacity.get(),
            descriptor_set: self.descriptor_set.to_vec(),
            descriptor_hash: self.content_hash.to_string(),
            labels: self.labels.to_wire(),
        }
    }
}

/// The ops `only` names, which must each have a handler and be named once.
fn narrowed(only: Vec<String>, handlers: &Handlers) -> Result<Vec<OpId>, RegistrationError> {
    if only.is_empty() {
        return Err(RegistrationError::OpsEmpty);
    }
    let mut ops = BTreeSet::new();
    for text in only {
        let op: OpId = text
            .parse()
            .map_err(|source| RegistrationError::OpUnreadable { op: text, source })?;
        if handlers.handler(&op).is_none() {
            return Err(RegistrationError::OpNotHandled { op });
        }
        if !ops.insert(op.clone()) {
            return Err(RegistrationError::OpListedTwice { op });
        }
    }
    Ok(ops.into_iter().collect())
}

#[cfg(test)]
#[path = "registration_test.rs"]
mod registration_test;
