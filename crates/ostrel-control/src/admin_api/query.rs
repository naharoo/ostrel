//! The query string of a read: its filters and its page.

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use axum::extract::Query as AxumQuery;
use axum::http::Uri;
use ostrel_core::audit::{Cursor, Page};
use ostrel_values::Ts;

const DEFAULT_LIMIT: NonZeroU32 = NonZeroU32::MIN.saturating_add(49);
const MAX_LIMIT: u32 = 500;

/// Why a query string was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(super) enum QueryError {
    #[error("the query string is not valid")]
    Malformed,
    #[error("the query has an unknown parameter `{0}`")]
    Unknown(String),
    #[error("the query names `{0}` twice")]
    Repeated(String),
    #[error("the query needs `{0}`")]
    Missing(&'static str),
    #[error("the query's `{0}` is empty")]
    Empty(&'static str),
    #[error("the `limit` must be a whole number from 1 to 500")]
    InvalidLimit,
    #[error("the `since` must be microseconds since the Unix epoch")]
    InvalidSince,
    #[error(
        "the `state` must be one of ADMITTED, WAITING, QUEUED, RUNNING, BACKOFF, COMPLETED or NON_TERMINAL"
    )]
    InvalidState,
    #[error("the `partial` must be `allow`")]
    InvalidPartial,
    #[error("the `part` must be `request` or `result`")]
    InvalidPart,
    #[error("the `branch` names a branch of a result: it goes with `part=result`")]
    BranchOfTheRequest,
    #[error("the `branch` is not a group name: {0}")]
    InvalidBranch(String),
    #[error("the `against` must be a revision number")]
    InvalidAgainst,
    #[error("the `op` is not an op id: {0}")]
    InvalidOp(String),
    #[error("the `group` is not a group name: {0}")]
    InvalidGroup(String),
    #[error("the `node` is not a node id: {0}")]
    InvalidNode(String),
}

/// The parameters of a read, each named once.
#[derive(Debug)]
pub(super) struct Query {
    values: BTreeMap<String, String>,
}

impl Query {
    /// The query of `uri`, which may carry `cursor`, `limit` and the parameters `allowed` names.
    pub(super) fn parse(uri: &Uri, allowed: &[&'static str]) -> Result<Self, QueryError> {
        let AxumQuery(pairs) = AxumQuery::<Vec<(String, String)>>::try_from_uri(uri)
            .map_err(|_rejection| QueryError::Malformed)?;
        let mut values = BTreeMap::new();
        for (name, value) in pairs {
            if !matches!(name.as_str(), "cursor" | "limit") && !allowed.contains(&name.as_str()) {
                return Err(QueryError::Unknown(name));
            }
            if values.insert(name.clone(), value).is_some() {
                return Err(QueryError::Repeated(name));
            }
        }
        Ok(Self { values })
    }

    /// The value of a filter, or `None` when the query does not name it.
    pub(super) fn filter(&self, name: &'static str) -> Result<Option<&str>, QueryError> {
        match self.values.get(name) {
            None => Ok(None),
            Some(value) if value.is_empty() => Err(QueryError::Empty(name)),
            Some(value) => Ok(Some(value)),
        }
    }

    /// The value of a filter the query must name.
    pub(super) fn required(&self, name: &'static str) -> Result<&str, QueryError> {
        self.filter(name)?.ok_or(QueryError::Missing(name))
    }

    /// Refuses a query that names `cursor` or `limit`, for a read that answers one thing, not a list.
    pub(super) fn refuse_paging(&self) -> Result<(), QueryError> {
        for name in ["cursor", "limit"] {
            if self.values.contains_key(name) {
                return Err(QueryError::Unknown(name.to_owned()));
            }
        }
        Ok(())
    }

    /// The `since` filter.
    pub(super) fn since(&self) -> Result<Option<Ts>, QueryError> {
        self.filter("since")?
            .map(|text| {
                text.parse::<i64>()
                    .ok()
                    .and_then(|micros| Ts::try_from(micros).ok())
                    .ok_or(QueryError::InvalidSince)
            })
            .transpose()
    }

    /// The page the query asks for.
    pub(super) fn page(&self) -> Result<Page, QueryError> {
        let after = self
            .filter("cursor")?
            .and_then(|text| Cursor::try_from(text).ok());
        let limit = match self.values.get("limit") {
            None => DEFAULT_LIMIT,
            Some(text) => text
                .parse::<NonZeroU32>()
                .ok()
                .filter(|limit| limit.get() <= MAX_LIMIT)
                .ok_or(QueryError::InvalidLimit)?,
        };
        Ok(Page { after, limit })
    }
}

#[cfg(test)]
#[path = "query_test.rs"]
mod query_test;
