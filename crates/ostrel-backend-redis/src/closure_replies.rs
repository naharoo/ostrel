//! The replies of the steps that close ops to admission, look for their calls and reclaim them.

use ostrel_backend::types::{LiveCallLook, OpsClosing};
use ostrel_backend::{BackendError, Result};

use crate::reply::Fields;
use crate::shard::unusable;

pub(crate) fn ops_closing(mut reply: Fields) -> Result<OpsClosing> {
    let tag = reply.text()?;
    reply.finish()?;
    match tag.as_str() {
        "closed" => Ok(OpsClosing::Closed),
        "occupied" => Ok(OpsClosing::Occupied),
        "lease_unusable" => Err(unusable("lease of the closure")),
        _ => Err(BackendError::Invalid {
            detail: format!("close_ops answered {tag:?}"),
        }),
    }
}

pub(crate) fn ops_closed(mut reply: Fields) -> Result<bool> {
    let tag = reply.text()?;
    reply.finish()?;
    match tag.as_str() {
        "closed" => Ok(true),
        "open" => Ok(false),
        _ => Err(BackendError::Invalid {
            detail: format!("ops_closed_for answered {tag:?}"),
        }),
    }
}

pub(crate) fn contract_stands(mut reply: Fields) -> Result<bool> {
    let tag = reply.text()?;
    reply.finish()?;
    match tag.as_str() {
        "stands" => Ok(true),
        "gone" => Ok(false),
        _ => Err(BackendError::Invalid {
            detail: format!("reclaim_ops answered {tag:?}"),
        }),
    }
}

pub(crate) fn live_call_look(mut reply: Fields) -> Result<LiveCallLook> {
    let tag = reply.text()?;
    let look = match tag.as_str() {
        "found" => LiveCallLook::Found,
        "clear" => LiveCallLook::Clear,
        "more" => {
            let last = reply.text()?;
            LiveCallLook::More {
                after: last.parse().map_err(|_unparsed| BackendError::Invalid {
                    detail: format!("look_for_live_call named the call {last:?}"),
                })?,
            }
        }
        _ => {
            return Err(BackendError::Invalid {
                detail: format!("look_for_live_call answered {tag:?}"),
            });
        }
    };
    reply.finish()?;
    Ok(look)
}

#[cfg(test)]
#[path = "closure_replies_test.rs"]
mod closure_replies_test;
