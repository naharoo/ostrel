use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use ostrel_backend::types::{
    Cursor, Deregistration, GroupInfo, LeaseState, Page, Paged, RegFilter, RegRenewal,
    Registration, RegistrationInfo, SessionId,
};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::{GroupName, OpId, RegId};
use ostrel_values::NodeId;
use postgres_types::Type;
use tokio_postgres::Row;

use crate::backend::PostgresBackend;
use crate::functions::{column, only_row, parse_stored, unexpected, within};
use crate::ttl::{beyond_range, instant, ttl_micros};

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

/// A registration that serves at least one op, each once, and has an owning client.
fn check_registration(registration: &Registration) -> std::result::Result<(), MembershipError> {
    let reg_id = registration.reg_id;
    if registration.client_id.is_empty() {
        return Err(MembershipError::NoOwner { reg_id });
    }
    if registration.ops.is_empty() {
        return Err(MembershipError::NoOps { reg_id });
    }
    let mut seen = BTreeSet::new();
    if let Some(op) = registration.ops.iter().find(|op| !seen.insert(*op)) {
        return Err(MembershipError::RepeatedOp {
            reg_id,
            op: op.clone(),
        });
    }
    Ok(())
}

impl PostgresBackend {
    pub(crate) async fn store_registration(&self, r: Registration) -> Result<RegId> {
        check_registration(&r)?;
        let lease_ttl = ttl_micros(r.lease_ttl, "register")?;
        let ops: Vec<String> = r.ops.iter().map(ToString::to_string).collect();
        let label_names: Vec<&String> = r.labels.keys().collect();
        let label_values: Vec<&String> = r.labels.values().collect();
        let capacity = i64::from(r.capacity);
        let rows = self
            .mutate(
                "register",
                &[
                    (&r.reg_id.to_string(), Type::TEXT),
                    (&r.client_id, Type::TEXT),
                    (&r.session_id.as_str(), Type::TEXT),
                    (&r.node_id.to_string(), Type::TEXT),
                    (&r.group.to_string(), Type::TEXT),
                    (&ops, Type::TEXT_ARRAY),
                    (&capacity, Type::INT8),
                    (&label_names, Type::TEXT_ARRAY),
                    (&label_values, Type::TEXT_ARRAY),
                    (&lease_ttl, Type::INT8),
                    (&r.sdk, Type::TEXT),
                ],
            )
            .await?;
        let row = only_row(&rows, "register")?;
        match column::<String>(row, 0)?.as_str() {
            "registered" => Ok(r.reg_id),
            "redefined" => Err(MembershipError::Redefined { reg_id: r.reg_id }.into()),
            "other_owner" => Err(MembershipError::OtherOwner { reg_id: r.reg_id }.into()),
            "beyond_time_range" => Err(beyond_range(column(row, 1)?, r.lease_ttl)?),
            _ => Err(unexpected("register", "a known outcome")),
        }
    }

    pub(crate) async fn renew_leases(
        &self,
        session: &SessionId,
        regs: &[RegRenewal],
    ) -> Result<Vec<LeaseState>> {
        let function = "renew";
        let reg_ids: Vec<String> = regs.iter().map(|reg| reg.reg_id.to_string()).collect();
        let credits: Vec<i64> = regs
            .iter()
            .map(|reg| i64::from(reg.advertised_credits))
            .collect();
        let rows = self
            .mutate(
                function,
                &[
                    (&session.as_str(), Type::TEXT),
                    (&reg_ids, Type::TEXT_ARRAY),
                    (&credits, Type::INT8_ARRAY),
                ],
            )
            .await?;
        if let [row] = rows.as_slice()
            && column::<String>(row, 1)? == "beyond_time_range"
        {
            let ttl = Duration::from_micros(within(column(row, 3)?, function)?);
            return Err(beyond_range(column(row, 2)?, ttl)?);
        }
        if rows.len() != regs.len() {
            return Err(unexpected(function, "one lease state for each renewal"));
        }
        rows.iter()
            .map(|row| match column::<String>(row, 1)?.as_str() {
                "ok" => Ok(LeaseState::Ok {
                    expires_at: instant(column(row, 2)?)?,
                }),
                "gone" => Ok(LeaseState::Gone),
                _ => Err(unexpected(function, "a known lease state")),
            })
            .collect()
    }

    pub(crate) async fn remove_registration(&self, reg_id: &RegId) -> Result<Deregistration> {
        let rows = self
            .mutate("deregister", &[(&reg_id.to_string(), Type::TEXT)])
            .await?;
        match column::<String>(only_row(&rows, "deregister")?, 0)?.as_str() {
            "removed" => Ok(Deregistration::Removed),
            "absent" => Ok(Deregistration::Absent),
            _ => Err(unexpected("deregister", "a known outcome")),
        }
    }

    pub(crate) async fn groups_of(&self, op: &OpId, asker: &NodeId) -> Result<Vec<GroupInfo>> {
        let function = "members_of";
        let rows = self
            .read(
                function,
                &[
                    (&op.to_string(), Type::TEXT),
                    (&asker.to_string(), Type::TEXT),
                ],
            )
            .await?;
        rows.iter()
            .map(|row| {
                Ok(GroupInfo {
                    group: parse_stored(&column::<String>(row, 0)?, function)?,
                    live_registrations: within(column(row, 1)?, function)?,
                    advertised_credits: within(column(row, 2)?, function)?,
                    running_attempts: within(column(row, 3)?, function)?,
                    local_registrations: within(column(row, 4)?, function)?,
                    local_credits: within(column(row, 5)?, function)?,
                })
            })
            .collect()
    }

    pub(crate) async fn list_registrations(
        &self,
        f: RegFilter,
        page: Page,
    ) -> Result<Paged<RegistrationInfo>> {
        let function = "registrations_page";
        let after = page
            .after
            .map(|cursor| {
                parse_stored::<RegId>(cursor.as_str(), function)
                    .map(|reg_id| reg_id.to_string())
                    .map_err(|_foreign| MembershipError::ForeignCursor { cursor })
            })
            .transpose()?;
        let limit = i64::from(page.limit.get());
        let rows = self
            .read(
                function,
                &[
                    (&after, Type::TEXT),
                    (&(limit + 1), Type::INT8),
                    (&f.op.as_ref().map(ToString::to_string), Type::TEXT),
                    (&f.group.as_ref().map(ToString::to_string), Type::TEXT),
                    (&f.node.map(|node| node.to_string()), Type::TEXT),
                ],
            )
            .await?;
        let mut items = rows
            .iter()
            .map(registration_info)
            .collect::<Result<Vec<_>>>()?;
        let wanted = usize::try_from(page.limit.get()).unwrap_or(usize::MAX);
        let next = if items.len() > wanted {
            items.truncate(wanted);
            items
                .last()
                .map(|last| cursor_after(last.registration.reg_id))
                .transpose()?
        } else {
            None
        };
        Ok(Paged { items, next })
    }

    pub(crate) async fn sweep_registrations(&self, batch: u32) -> Result<u64> {
        let rows = self
            .mutate("sweep_registrations", &[(&i64::from(batch), Type::INT8)])
            .await?;
        within(
            column(only_row(&rows, "sweep_registrations")?, 0)?,
            "sweep_registrations",
        )
    }
}

fn cursor_after(reg_id: RegId) -> Result<Cursor> {
    Cursor::try_from(reg_id.to_string())
        .map_err(|_empty| unexpected("registrations_page", "a registration id that is not empty"))
}

/// Reads `reg id, client, session, node, group, ops, capacity, credits, label names, label values, lease ttl,
/// expires_at, sdk`.
fn registration_info(row: &Row) -> Result<RegistrationInfo> {
    let function = "registrations_page";
    let ops: Vec<String> = column(row, 5)?;
    let label_names: Vec<String> = column(row, 8)?;
    let label_values: Vec<String> = column(row, 9)?;
    let session: String = column(row, 2)?;
    Ok(RegistrationInfo {
        registration: Registration {
            reg_id: parse_stored(&column::<String>(row, 0)?, function)?,
            client_id: column(row, 1)?,
            session_id: SessionId::try_from(session)
                .map_err(|_empty| unexpected(function, "a session id that is not empty"))?,
            node_id: parse_stored(&column::<String>(row, 3)?, function)?,
            group: parse_stored::<GroupName>(&column::<String>(row, 4)?, function)?,
            ops: ops
                .iter()
                .map(|op| parse_stored(op, function))
                .collect::<Result<_>>()?,
            capacity: within(column(row, 6)?, function)?,
            labels: label_names
                .into_iter()
                .zip(label_values)
                .collect::<BTreeMap<_, _>>(),
            lease_ttl: Duration::from_micros(within(column(row, 10)?, function)?),
            sdk: column(row, 12)?,
        },
        advertised_credits: within(column(row, 7)?, function)?,
        expires_at: instant(column(row, 11)?)?,
    })
}

#[cfg(test)]
#[path = "membership_test.rs"]
mod membership_test;
