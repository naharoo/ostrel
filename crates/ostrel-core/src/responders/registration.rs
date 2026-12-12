//! What a node accepts of a `Register`: the ops of one contract, its settings, and the rules each op must pass.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::SystemTime;

use ostrel_auth::authz::AuthzDefaultRules;
use ostrel_auth::cel::{CelCompiler, ClientIdentity};
use ostrel_config::{CapsConfig, RespondersConfig};
use ostrel_proto::identifiers::{
    ContractPackage, GroupName, GroupNameError, IdError, OpId, OpIdError, RegId,
};
use ostrel_proto::ostrel::gateway::v1::{ExchangePattern, RejectReason};
use ostrel_registry::breaking_changes::{
    ContractDescriptors, IncompatibleContract, ReadContractError, check_responder_compatibility,
};
use ostrel_registry::contract_descriptor::exchange_pattern;
use ostrel_registry::latest_revisions::{LatestRevisions, LoadedOp, LoadedRevision, OpValidity};
use ostrel_registry::op_policy::{ClusterPolicy, EffectiveOpPolicy};

use super::credits::SessionRegistrations;
use super::responder_contract::{ResponderContract, ResponderContractError};
use super::serve_rule::{ServeDenied, authorize_serve};
use super::settings::{Capacity, CapacityError, InstanceLabelsError};
use crate::capabilities::{Party, StreamsCapability, StreamsNotListed, require_streams};
use crate::supported_semantics::{UnsupportedFeature, check_supported_semantics};

/// A `Register` frame as the core takes it, with every value still as the responder wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrationRequest {
    /// Set on a resume, which re-binds the registration it names to this Session.
    pub reg_id: Option<String>,
    pub group: String,
    /// The ops of one contract.
    pub ops: Vec<String>,
    pub capacity: u32,
    /// The canonical descriptor set of the contract the ops belong to, as the responder's codegen embedded it.
    pub descriptor_set: Vec<u8>,
    pub descriptor_hash: String,
    /// The labels the registration declares, which are all it has.
    pub labels: BTreeMap<String, String>,
}

/// A `Register` the node accepted, with every value parsed once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedRegistration {
    pub reg_id: RegId,
    pub group: GroupName,
    pub ops: Vec<OpId>,
    pub capacity: Capacity,
}

/// What a registration is checked against: the revisions the node holds and the cluster's rules.
pub struct RegistrationRules<'a> {
    pub latest: &'a LatestRevisions,
    pub policy: Arc<ClusterPolicy>,
    pub cel: &'a CelCompiler,
    pub authz_defaults: &'a AuthzDefaultRules,
    pub responders: &'a RespondersConfig,
    pub caps: &'a CapsConfig,
}

/// Why a registration was refused. The responder is told the reason and the violations, and never which
/// authorization rule failed.
#[derive(Debug, Clone, PartialEq)]
pub enum RegisterRefused {
    RegIdNotARegId {
        named: String,
        error: IdError,
    },
    GroupNotAGroupName {
        named: String,
        error: GroupNameError,
    },
    NoOps,
    OpNotAnOpId {
        named: String,
        error: OpIdError,
    },
    /// The descriptor set and hash are one contract's, so the ops of one registration are too.
    TwoContracts {
        first: ContractPackage,
        second: ContractPackage,
    },
    Capacity(CapacityError),
    TooManyRegistrations {
        held: usize,
        max: u32,
    },
    UnknownContract {
        package: ContractPackage,
    },
    OpNotInLatest {
        op: OpId,
    },
    OpInvalid {
        op: OpId,
    },
    NotYetSupported {
        op: OpId,
        feature: UnsupportedFeature,
    },
    /// An op of a streaming exchange pattern, registered by a responder that does not list `streams`.
    StreamsNotListed {
        op: OpId,
        missing: StreamsNotListed,
    },
    /// The latest revision of the contract no longer reads, so the node can compare nothing against it.
    LatestUnreadable(ReadContractError),
    Contract(ResponderContractError),
    Incompatible(IncompatibleContract),
    /// The denial is boxed to keep a refusal small enough to return by value.
    ServeDenied {
        op: OpId,
        denial: Box<ServeDenied>,
    },
    /// The Backend holds a live registration under this id that this client cannot re-bind: it belongs to
    /// another client, or the request defines another group or other ops than it was registered with. The
    /// Backend does not say which, and answers the same either way.
    RegIdTaken {
        reg_id: RegId,
    },
    /// The labels the registration declares break a bound an instance is held to.
    Labels(InstanceLabelsError),
}

impl RegisterRefused {
    /// The reason the responder is told.
    pub fn reason(&self) -> RejectReason {
        match self {
            Self::RegIdNotARegId { .. }
            | Self::GroupNotAGroupName { .. }
            | Self::NoOps
            | Self::OpNotAnOpId { .. }
            | Self::TwoContracts { .. }
            | Self::Capacity(_)
            | Self::Labels(_)
            | Self::TooManyRegistrations { .. } => RejectReason::InvalidArgument,
            Self::UnknownContract { .. } => RejectReason::NotFound,
            Self::OpInvalid { .. } | Self::LatestUnreadable(_) => RejectReason::PolicyInvalid,
            Self::NotYetSupported { .. } | Self::StreamsNotListed { .. } => {
                RejectReason::Unsupported
            }
            Self::OpNotInLatest { .. } | Self::Contract(_) | Self::Incompatible(_) => {
                RejectReason::IncompatibleContract
            }
            Self::ServeDenied { .. } | Self::RegIdTaken { .. } => RejectReason::PermissionDenied,
        }
    }

    /// The violations the responder is told, never empty.
    pub fn violations(&self) -> Vec<String> {
        match self {
            Self::Incompatible(incompatible) => incompatible
                .violations()
                .iter()
                .map(ToString::to_string)
                .collect(),
            Self::ServeDenied { op, denial } => vec![format!("{op}: {}", denied(denial))],
            Self::NotYetSupported { op, feature } => vec![format!("{op}: {feature}")],
            Self::StreamsNotListed { op, missing } => vec![format!("{op}: {missing}")],
            Self::OpInvalid { op } => {
                vec![format!("{op} is invalid under the current configuration")]
            }
            Self::OpNotInLatest { op } => vec![format!("{op} is not in the latest revision")],
            Self::RegIdNotARegId { named, error } => {
                vec![format!(
                    "reg_id {named:?} is not a registration id: {error}"
                )]
            }
            Self::GroupNotAGroupName { named, error } => {
                vec![format!("group {named:?} is not a group name: {error}")]
            }
            Self::NoOps => vec!["a registration serves at least one op".to_owned()],
            Self::OpNotAnOpId { named, error } => {
                vec![format!("op {named:?} is not an op id: {error}")]
            }
            Self::TwoContracts { first, second } => vec![format!(
                "the ops of one registration belong to one contract, not to both {first} and {second}"
            )],
            Self::RegIdTaken { reg_id } => vec![format!(
                "registration {reg_id} is live and belongs to another client or defines another group or other ops, and only its owner re-binds it as it was defined"
            )],
            Self::Capacity(error) => vec![error.to_string()],
            Self::Labels(error) => vec![error.to_string()],
            Self::TooManyRegistrations { held, max } => vec![format!(
                "the Session holds {held} registrations, and responders.max_registrations_per_session allows {max}"
            )],
            Self::UnknownContract { package } => {
                vec![format!("this node serves no revision of {package}")]
            }
            Self::LatestUnreadable(error) => vec![error.to_string()],
            Self::Contract(error) => vec![error.to_string()],
        }
    }
}

/// A denial never names the rule that produced it; the node logs that with the Session's context instead.
fn denied(denial: &ServeDenied) -> String {
    match denial {
        ServeDenied::Denied(_) => "permission denied".to_owned(),
        ServeDenied::Uncompilable(_) => denial.to_string(),
    }
}

/// Everything the node checks of a registration before it writes anything, in order: the request's own shape
/// and settings first, then the ops against the revision the node holds, then the authorization of every op,
/// and only then the responder's contract, which costs a canonicalisation.
pub fn accept_registration(
    request: &RegistrationRequest,
    client: &ClientIdentity,
    held: &SessionRegistrations,
    rules: &RegistrationRules<'_>,
    now: SystemTime,
) -> Result<AcceptedRegistration, RegisterRefused> {
    let reg_id = reg_id(request.reg_id.as_deref())?;
    let group = request.group.parse::<GroupName>().map_err(|error| {
        RegisterRefused::GroupNotAGroupName {
            named: request.group.clone(),
            error,
        }
    })?;
    let ops = ops(&request.ops)?;
    let package = one_contract(&ops)?;
    let capacity =
        Capacity::new(request.capacity, rules.caps).map_err(RegisterRefused::Capacity)?;
    room_for(held, &reg_id, rules.responders)?;
    let revision =
        rules
            .latest
            .contract(package)
            .ok_or_else(|| RegisterRefused::UnknownContract {
                package: package.clone(),
            })?;
    let policies = servable_ops(&revision, &ops, held.streams())?;
    for (op, policy) in &policies {
        authorize_serve(
            policy,
            client,
            op,
            &group,
            rules.cel,
            rules.authz_defaults,
            now,
        )
        .map_err(|denial| RegisterRefused::ServeDenied {
            op: op.clone(),
            denial: Box::new(denial),
        })?;
    }
    let responder = ResponderContract::read(
        package,
        &request.descriptor_set,
        &request.descriptor_hash,
        &rules.policy,
    )
    .map_err(RegisterRefused::Contract)?;
    let latest = ContractDescriptors::read(revision.pool().clone(), package, &rules.policy)
        .map_err(RegisterRefused::LatestUnreadable)?;
    check_responder_compatibility(&latest, responder.descriptors(), &ops)
        .map_err(RegisterRefused::Incompatible)?;
    Ok(AcceptedRegistration {
        reg_id,
        group,
        ops,
        capacity,
    })
}

/// The registration's id: the one a resume names, else a new one the node chooses.
fn reg_id(named: Option<&str>) -> Result<RegId, RegisterRefused> {
    match named {
        None => Ok(RegId::generate()),
        Some(named) => named
            .parse()
            .map_err(|error| RegisterRefused::RegIdNotARegId {
                named: named.to_owned(),
                error,
            }),
    }
}

fn ops(named: &[String]) -> Result<Vec<OpId>, RegisterRefused> {
    named
        .iter()
        .map(|name| {
            name.parse().map_err(|error| RegisterRefused::OpNotAnOpId {
                named: name.clone(),
                error,
            })
        })
        .collect()
}

/// The contract every op belongs to; the descriptor set and hash of a `Register` are that one contract's. A
/// registration that names no op has no contract either, which is where it is refused.
fn one_contract(ops: &[OpId]) -> Result<&ContractPackage, RegisterRefused> {
    let mut packages = ops.iter().map(OpId::package);
    let first = packages.next().ok_or(RegisterRefused::NoOps)?;
    match packages.find(|package| *package != first) {
        Some(second) => Err(RegisterRefused::TwoContracts {
            first: first.clone(),
            second: second.clone(),
        }),
        None => Ok(first),
    }
}

/// Whether the Session may hold one more registration. Re-registering one it already holds takes no room.
fn room_for(
    held: &SessionRegistrations,
    reg_id: &RegId,
    responders: &RespondersConfig,
) -> Result<(), RegisterRefused> {
    if held.holds(reg_id) {
        return Ok(());
    }
    let count = held.count();
    if u32::try_from(count).unwrap_or(u32::MAX) >= responders.max_registrations_per_session {
        return Err(RegisterRefused::TooManyRegistrations {
            held: count,
            max: responders.max_registrations_per_session,
        });
    }
    Ok(())
}

/// The policy of every op the registration names, refused as soon as one is not in the revision, is INVALID,
/// or needs call semantics the core loop does not serve yet.
fn servable_ops(
    revision: &LoadedRevision,
    ops: &[OpId],
    streams: StreamsCapability,
) -> Result<BTreeMap<OpId, EffectiveOpPolicy>, RegisterRefused> {
    let mut policies = BTreeMap::new();
    for op in ops {
        let (loaded, pattern) = served_op(revision, op)
            .ok_or_else(|| RegisterRefused::OpNotInLatest { op: op.clone() })?;
        let OpValidity::Valid(valid) = loaded.validity() else {
            return Err(RegisterRefused::OpInvalid { op: op.clone() });
        };
        require_streams(streams, Party::Responder, pattern).map_err(|missing| {
            RegisterRefused::StreamsNotListed {
                op: op.clone(),
                missing,
            }
        })?;
        check_supported_semantics(valid.policy(), pattern).map_err(|feature| {
            RegisterRefused::NotYetSupported {
                op: op.clone(),
                feature,
            }
        })?;
        policies.insert(op.clone(), valid.policy().clone());
    }
    Ok(policies)
}

/// The op of the revision with the exchange pattern of its rpc, which the revision's pool holds for every op
/// it loaded; `None` when the revision has no such op.
fn served_op<'r>(
    revision: &'r LoadedRevision,
    op: &OpId,
) -> Option<(&'r LoadedOp, ExchangePattern)> {
    let loaded = revision.op(op)?;
    let method = revision
        .pool()
        .get_service_by_name(&format!("{}.{}", op.package(), op.service()))?
        .methods()
        .find(|method| method.name() == op.method())?;
    Some((loaded, exchange_pattern(&method)))
}

#[cfg(test)]
#[path = "registration_test.rs"]
mod registration_test;
