//! The replies of the steps that close ops to admission, look for their calls and reclaim them.

use ostrel_backend::Result;
use ostrel_backend::types::{LiveCallLook, OpsClosing};

use crate::reply::Fields;
use crate::shard::unusable;

pub(crate) fn ops_closing(mut reply: Fields) -> Result<OpsClosing> {
    let tag = reply.text()?;
    let closing = match tag.as_str() {
        "closed" => OpsClosing::Closed,
        "occupied" => OpsClosing::Occupied,
        "lease_unusable" => return Err(unusable("lease of the closure")),
        _ => return Err(reply.unknown_tag(&tag)),
    };
    reply.finish()?;
    Ok(closing)
}

pub(crate) fn ops_closed(mut reply: Fields) -> Result<bool> {
    let tag = reply.text()?;
    let closed = match tag.as_str() {
        "closed" => true,
        "open" => false,
        _ => return Err(reply.unknown_tag(&tag)),
    };
    reply.finish()?;
    Ok(closed)
}

pub(crate) fn contract_stands(mut reply: Fields) -> Result<bool> {
    let tag = reply.text()?;
    let stands = match tag.as_str() {
        "stands" => true,
        "gone" => false,
        _ => return Err(reply.unknown_tag(&tag)),
    };
    reply.finish()?;
    Ok(stands)
}

pub(crate) fn live_call_look(mut reply: Fields) -> Result<LiveCallLook> {
    let tag = reply.text()?;
    let look = match tag.as_str() {
        "found" => LiveCallLook::Found,
        "clear" => LiveCallLook::Clear,
        "more" => {
            let last = reply.text()?;
            LiveCallLook::More {
                after: last
                    .parse()
                    .map_err(|_unparsed| reply.unexpected_word("a call id", &last))?,
            }
        }
        _ => return Err(reply.unknown_tag(&tag)),
    };
    reply.finish()?;
    Ok(look)
}

#[cfg(test)]
#[path = "closure_replies_test.rs"]
mod closure_replies_test;
