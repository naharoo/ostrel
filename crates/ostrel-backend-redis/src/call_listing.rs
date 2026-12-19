use std::num::NonZeroU32;

use ostrel_backend::types::{CallFilter, CallState, CallSummary, Cursor, Page, Paged, StateFilter};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::CallId;
use redis::Value;

use crate::call_record::{CALL_STATES, call_state, state_name};
use crate::outcomes::call_outcome;
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ListCallsError {
    #[error("the calls listing did not hand out cursor {cursor}")]
    ForeignCursor { cursor: Cursor },
}

impl From<ListCallsError> for BackendError {
    fn from(error: ListCallsError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

/// The index a listing reads: every call, only the calls not completed, which a listing that matches no terminal
/// state needs alone, or only the calls an op has waiting for a responder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CallIndex {
    All,
    Active,
    Waiting,
}

impl CallIndex {
    fn name(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Active => "active",
            Self::Waiting => "waiting",
        }
    }
}

/// A page of the calls matching a filter, by call id, resuming after the call id its cursor names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CallListing {
    filter: CallFilter,
    after: Option<CallId>,
    limit: NonZeroU32,
}

impl CallListing {
    pub(crate) fn new(filter: CallFilter, page: Page) -> Result<Self, ListCallsError> {
        let after = page
            .after
            .map(|cursor| {
                cursor
                    .as_str()
                    .parse()
                    .map_err(|_not_a_call_id| ListCallsError::ForeignCursor { cursor })
            })
            .transpose()?;
        Ok(Self {
            filter,
            after,
            limit: page.limit,
        })
    }

    /// The cursor's call id, one item more than the page holds (which tells whether a next page exists), the index
    /// to read, the op, each of client and tenant as whether it filters and its value (an empty one being a value),
    /// whether the listing is since a time and that time in microseconds, and the names of the states that match,
    /// none meaning every state.
    pub(crate) fn args(&self) -> ScriptArgs {
        let optional = |args: ScriptArgs, value: Option<&String>| match value {
            Some(value) => args.text("1").text(value),
            None => args.text("0").text(""),
        };
        let args = ScriptArgs::new()
            .text(self.after.map_or_default(|call_id| call_id.to_string()))
            .text(u64::from(self.limit.get()) + 1)
            .text(self.index().name())
            .text(self.filter.op.as_ref().map_or_default(ToString::to_string));
        let args = optional(
            optional(args, self.filter.client_id.as_ref()),
            self.filter.tenant.as_ref(),
        );
        let args = match self.filter.since {
            Some(since) => args.text("1").text(since.unix_micros()),
            None => args.text("0").text(""),
        };
        args.list(self.state_names().into_iter())
    }

    fn index(&self) -> CallIndex {
        if self.filter.op.is_some()
            && self.filter.state == Some(StateFilter::Is(CallState::Waiting))
        {
            CallIndex::Waiting
        } else if self.matches_a_terminal_state() {
            CallIndex::All
        } else {
            CallIndex::Active
        }
    }

    fn matches_a_terminal_state(&self) -> bool {
        match self.filter.state {
            None => true,
            Some(state) => CALL_STATES
                .into_iter()
                .any(|candidate| candidate.is_terminal() && state.matches(candidate)),
        }
    }

    fn state_names(&self) -> Vec<&'static str> {
        self.filter.state.map_or_default(names_matching)
    }

    pub(crate) fn page(&self, reply: Value) -> Result<Paged<CallSummary>> {
        let mut items = Fields::new(ScriptName::Calls, reply)?
            .rows()?
            .into_iter()
            .map(summary)
            .collect::<Result<Vec<_>>>()?;
        let limit = usize::try_from(self.limit.get()).unwrap_or(usize::MAX);
        let next = if items.len() > limit {
            items.truncate(limit);
            items.last().map(|last| cursor_after(last.call_id))
        } else {
            None
        };
        Ok(Paged { items, next })
    }
}

fn names_matching(state: StateFilter) -> Vec<&'static str> {
    CALL_STATES
        .into_iter()
        .filter(|candidate| state.matches(*candidate))
        .map(state_name)
        .collect()
}

#[expect(
    clippy::expect_used,
    reason = "a call id is never empty text, so it is always a valid cursor"
)]
fn cursor_after(call_id: CallId) -> Cursor {
    Cursor::try_from(call_id.to_string()).expect("a call id is never empty")
}

/// Reads `call_id, op, state, tenant, scope, client_id, admitted_at, deadline, [outcome]`.
fn summary(mut row: Fields) -> Result<CallSummary> {
    let call_id = listed_call_id(&mut row)?;
    let op = row.parse()?;
    let state = listed_state(&mut row)?;
    let tenant = row.text()?;
    let scope = row.text()?;
    let client_id = row.text()?;
    let admitted_at = row.ts()?;
    let deadline = row.ts()?;
    let outcome = call_outcome(row.nested()?, &call_id.to_string())?;
    row.finish()?;
    Ok(CallSummary {
        call_id,
        op,
        state,
        tenant,
        scope,
        client_id,
        admitted_at,
        deadline,
        outcome,
    })
}

fn listed_call_id(row: &mut Fields) -> Result<CallId> {
    let text = row.text()?;
    text.parse()
        .map_err(|_not_a_call_id| row.unexpected_word("a call id", &text))
}

fn listed_state(row: &mut Fields) -> Result<CallState> {
    let name = row.text()?;
    call_state(&name).ok_or_else(|| row.unexpected_word("a call state", &name))
}

#[cfg(test)]
#[path = "call_listing_test.rs"]
mod call_listing_test;
