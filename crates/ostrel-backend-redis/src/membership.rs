use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::types::{
    Cursor, Deregistration, GroupInfo, LeaseState, Page, Paged, RegFilter, RegRenewal,
    Registration, RegistrationInfo, SessionId,
};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::{GroupName, OpId, RegId};
use redis::Value;

use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};
use crate::ttl::{Ttl, TtlError};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum MembershipError {
    #[error("registration {reg_id} serves no op")]
    NoOps { reg_id: RegId },
    #[error("registration {reg_id} lists op {op} more than once")]
    RepeatedOp { reg_id: RegId, op: OpId },
    #[error("registration {reg_id} is live with another group or other ops")]
    Redefined { reg_id: RegId },
    #[error("registration {reg_id} has no owning client")]
    NoOwner { reg_id: RegId },
    #[error("registration {reg_id} belongs to another client")]
    OtherOwner { reg_id: RegId },
    #[error("the registrations listing did not hand out cursor {cursor}")]
    ForeignCursor { cursor: Cursor },
}

impl From<MembershipError> for BackendError {
    fn from(error: MembershipError) -> Self {
        match error {
            MembershipError::Redefined { .. } | MembershipError::OtherOwner { .. } => {
                Self::Conflict {
                    detail: error.to_string(),
                }
            }
            MembershipError::NoOwner { .. }
            | MembershipError::NoOps { .. }
            | MembershipError::RepeatedOp { .. }
            | MembershipError::ForeignCursor { .. } => Self::Invalid {
                detail: error.to_string(),
            },
        }
    }
}

/// A registration to store: it serves at least one op, each once, under a lease the Backend can represent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Registering<'r> {
    registration: &'r Registration,
    lease_ttl: Ttl,
}

impl<'r> Registering<'r> {
    pub(crate) fn new(registration: &'r Registration) -> Result<Self> {
        let reg_id = registration.reg_id;
        if registration.client_id.is_empty() {
            return Err(MembershipError::NoOwner { reg_id }.into());
        }
        if registration.ops.is_empty() {
            return Err(MembershipError::NoOps { reg_id }.into());
        }
        let mut seen = BTreeSet::new();
        if let Some(op) = registration.ops.iter().find(|op| !seen.insert(*op)) {
            return Err(MembershipError::RepeatedOp {
                reg_id,
                op: op.clone(),
            }
            .into());
        }
        Ok(Self {
            registration,
            lease_ttl: crate::ttl::ttl(registration.lease_ttl)?,
        })
    }

    /// The arguments of `register`; `channel` announces the membership change of each op.
    pub(crate) fn args(&self, channel: &str) -> ScriptArgs {
        let r = self.registration;
        let args = ScriptArgs::new()
            .text(r.reg_id)
            .text(&r.client_id)
            .text(&r.session_id)
            .text(r.node_id)
            .text(&r.group)
            .text(r.capacity)
            .text(self.lease_ttl.micros())
            .text(channel)
            .list(r.ops.iter())
            .text(r.labels.len());
        r.labels
            .iter()
            .fold(args, |args, (name, value)| args.text(name).text(value))
            .text(r.sdk.as_deref().unwrap_or_default())
    }

    pub(crate) fn outcome(&self, reply: Value) -> Result<()> {
        let mut reply = Fields::new(ScriptName::Register, reply)?;
        let tag = reply.text()?;
        match tag.as_str() {
            "registered" => reply.finish(),
            "redefined" => Err(MembershipError::Redefined {
                reg_id: self.registration.reg_id,
            }
            .into()),
            "other_owner" => Err(MembershipError::OtherOwner {
                reg_id: self.registration.reg_id,
            }
            .into()),
            "beyond_time_range" => Err(crate::ttl::beyond_range(self.lease_ttl, &mut reply)),
            _ => Err(reply.unknown_tag(&tag)),
        }
    }
}

pub(crate) fn renew_args(session: &SessionId, renewals: &[RegRenewal]) -> ScriptArgs {
    renewals.iter().fold(
        ScriptArgs::new().text(session).text(renewals.len()),
        |args, renewal| args.text(renewal.reg_id).text(renewal.advertised_credits),
    )
}

/// One lease state per renewal, in order.
pub(crate) fn leases(reply: Value) -> Result<Vec<LeaseState>> {
    let mut reply = Fields::new(ScriptName::Renew, reply)?;
    let tag = reply.text()?;
    match tag.as_str() {
        "renewed" => {
            let leases = reply.nested()?.rows()?.into_iter().map(lease).collect();
            reply.finish()?;
            leases
        }
        "beyond_time_range" => {
            let from = reply.ts()?;
            let lease_ttl = Duration::from_micros(reply.number()?);
            reply.finish()?;
            Err(TtlError::EndsBeyondRange {
                from,
                ttl: lease_ttl,
            }
            .into())
        }
        _ => Err(reply.unknown_tag(&tag)),
    }
}

fn lease(mut row: Fields) -> Result<LeaseState> {
    let tag = row.text()?;
    let lease = match tag.as_str() {
        "ok" => LeaseState::Ok {
            expires_at: row.ts()?,
        },
        "gone" => LeaseState::Gone,
        _ => return Err(row.unknown_tag(&tag)),
    };
    row.finish()?;
    Ok(lease)
}

pub(crate) fn deregister_args(reg_id: RegId, channel: &str) -> ScriptArgs {
    ScriptArgs::new().text(reg_id).text(channel)
}

/// What the `deregister` script says it did: removed a live registration, or found none.
pub(crate) fn deregistration(reply: Value) -> Result<Deregistration> {
    let mut reply = Fields::new(ScriptName::Deregister, reply)?;
    let tag = reply.text()?;
    let outcome = match tag.as_str() {
        "removed" => Deregistration::Removed,
        "absent" => Deregistration::Absent,
        _ => return Err(reply.unknown_tag(&tag)),
    };
    reply.finish()?;
    Ok(outcome)
}

/// One entry per group from the live registrations the `members` script lists, by group name.
pub(crate) fn group_members(reply: Value) -> Result<Vec<GroupInfo>> {
    let mut groups: BTreeMap<GroupName, GroupInfo> = BTreeMap::new();
    for mut row in Fields::new(ScriptName::Members, reply)?.rows()? {
        let group: GroupName = row.parse()?;
        let advertised_credits: u32 = row.number()?;
        let running_attempts: u64 = row.number()?;
        let is_local: u8 = row.number()?;
        row.finish()?;
        let info = groups.entry(group.clone()).or_insert_with(|| GroupInfo {
            group,
            live_registrations: 0,
            advertised_credits: 0,
            running_attempts: 0,
            local_registrations: 0,
            local_credits: 0,
        });
        info.live_registrations += 1;
        info.advertised_credits += u64::from(advertised_credits);
        if is_local == 1 {
            info.local_registrations += 1;
            info.local_credits += u64::from(advertised_credits);
        }
        info.running_attempts = running_attempts;
    }
    Ok(groups.into_values().collect())
}

/// A page of the registrations listing. A page's cursor is the reg id of its last item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Listing {
    filter: RegFilter,
    after: Option<RegId>,
    limit: NonZeroU32,
}

impl Listing {
    pub(crate) fn new(filter: RegFilter, page: Page) -> Result<Self> {
        let after = page
            .after
            .map(|cursor| {
                cursor
                    .as_str()
                    .parse()
                    .map_err(|_not_a_reg_id| MembershipError::ForeignCursor { cursor })
            })
            .transpose()?;
        Ok(Self {
            filter,
            after,
            limit: page.limit,
        })
    }

    /// Asks for one item more than the page holds, which tells whether a next page exists.
    pub(crate) fn args(&self) -> ScriptArgs {
        ScriptArgs::new()
            .text(self.after.map_or_default(|reg_id| reg_id.to_string()))
            .text(u64::from(self.limit.get()) + 1)
            .text(self.filter.op.as_ref().map_or_default(ToString::to_string))
            .text(
                self.filter
                    .group
                    .as_ref()
                    .map_or_default(ToString::to_string),
            )
            .text(self.filter.node.map_or_default(|node| node.to_string()))
    }

    pub(crate) fn page(&self, reply: Value) -> Result<Paged<RegistrationInfo>> {
        let mut items = Fields::new(ScriptName::Registrations, reply)?
            .rows()?
            .into_iter()
            .map(registration_info)
            .collect::<Result<Vec<_>>>()?;
        let limit = usize::try_from(self.limit.get()).unwrap_or(usize::MAX);
        let next = if items.len() > limit {
            items.truncate(limit);
            items
                .last()
                .map(|last| cursor_after(last.registration.reg_id))
        } else {
            None
        };
        Ok(Paged { items, next })
    }
}

#[expect(
    clippy::expect_used,
    reason = "a reg id is never empty text, so it is always a valid cursor"
)]
fn cursor_after(reg_id: RegId) -> Cursor {
    Cursor::try_from(reg_id.to_string()).expect("a reg id is never empty")
}

/// Reads `reg_id, client, session, node, group, [ops], capacity, advertised_credits, [label, value, …],
/// lease_ttl, expires_at, sdk`, the SDK being empty text when the Session declared none.
fn registration_info(mut row: Fields) -> Result<RegistrationInfo> {
    let reg_id = row.parse()?;
    let client_id = row.text()?;
    let session_id = SessionId::try_from(row.text()?)
        .map_err(|_empty| row.unexpected_word("a session id", ""))?;
    let node_id = row.parse()?;
    let group = row.parse()?;
    let mut op_fields = row.nested()?;
    let mut ops = Vec::new();
    while !op_fields.is_empty() {
        ops.push(op_fields.parse()?);
    }
    let capacity = row.number()?;
    let advertised_credits = row.number()?;
    let mut label_fields = row.nested()?;
    let mut labels = BTreeMap::new();
    while !label_fields.is_empty() {
        labels.insert(label_fields.text()?, label_fields.text()?);
    }
    let lease_ttl = Duration::from_micros(row.number()?);
    let expires_at = row.ts()?;
    let sdk = Some(row.text()?).filter(|declared| !declared.is_empty());
    row.finish()?;
    Ok(RegistrationInfo {
        registration: Registration {
            reg_id,
            client_id,
            session_id,
            node_id,
            group,
            ops,
            capacity,
            labels,
            lease_ttl,
            sdk,
        },
        advertised_credits,
        expires_at,
    })
}

#[cfg(test)]
#[path = "membership_test.rs"]
mod membership_test;
