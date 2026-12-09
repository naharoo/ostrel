//! The connections benchmark: connections to one node, each holding one call open, until the count asked for or
//! the first refusal.

use std::error::Error;

use futures_util::future::join_all;
use ostrel_bench::connections::{
    Held, classify, open_files_of_limits, resident_bytes_of_status, steps,
};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_sdk::{Attachment, Client};

use crate::benches::held_call;
use crate::rig::{BenchError, Rig};

/// The connections opened together: more would measure the harness's own burst of connects.
const OPENING_TOGETHER: usize = 50;

struct Refused {
    os_error: Option<i32>,
    text: String,
}

/// Connections to the node of `rig` up to `asked`, one held call on each, and what the node's process then holds.
pub(crate) async fn connections(rig: &Rig, asked: usize) -> Result<Held, BenchError> {
    let pid = rig.node_pid()?;
    let mut holders: Vec<(Client, Attachment)> = Vec::with_capacity(asked);
    let mut bound = None;
    'steps: for target in steps(asked) {
        while holders.len() < target {
            let chunk = (target - holders.len()).min(OPENING_TOGETHER);
            let first = holders.len();
            let opened = join_all((0..chunk).map(|offset| open_one(rig, first + offset))).await;
            let mut refusal = None;
            for result in opened {
                match result {
                    Ok(holder) => holders.push(holder),
                    Err(refused) => refusal = refusal.or(Some(refused)),
                }
            }
            if let Some(refused) = refusal {
                bound = Some(bound_of(pid, &refused)?);
                break 'steps;
            }
        }
    }
    let status = std::fs::read_to_string(format!("/proc/{pid}/status"))?;
    Ok(Held {
        asked,
        held: holders.len(),
        resident_bytes: resident_bytes_of_status(&status)?,
        bound,
    })
}

async fn open_one(rig: &Rig, index: usize) -> Result<(Client, Attachment), Refused> {
    let client = match rig.callers(1).await {
        Ok(mut callers) => callers.pop().ok_or_else(|| Refused {
            os_error: None,
            text: "a caller was asked for and none came".to_owned(),
        })?,
        Err(error) => return Err(refusal_of(error.as_ref())),
    };
    let order = Behaviour::Gate("held".to_owned()).order_id(&format!("held-{index}"));
    let call = held_call(&order).map_err(|error| refusal_of(error.as_ref()))?;
    match client.start(call).await {
        Ok(attachment @ Attachment::Running(_)) => Ok((client, attachment)),
        Ok(Attachment::Ended(completion)) => Err(Refused {
            os_error: None,
            text: format!("the held call ended: {completion:?}"),
        }),
        Err(failure) => Err(Refused {
            os_error: None,
            text: format!("the held call was not accepted: {failure:?}"),
        }),
    }
}

fn refusal_of(error: &(dyn Error + 'static)) -> Refused {
    let mut os_error = None;
    let mut chain = Some(error);
    while let Some(link) = chain {
        os_error = os_error.or_else(|| {
            link.downcast_ref::<std::io::Error>()
                .and_then(std::io::Error::raw_os_error)
        });
        chain = link.source();
    }
    Refused {
        os_error,
        text: error.to_string(),
    }
}

fn bound_of(pid: u32, refused: &Refused) -> Result<ostrel_bench::connections::Bound, BenchError> {
    let open = u64::try_from(std::fs::read_dir(format!("/proc/{pid}/fd"))?.count())?;
    let limits = std::fs::read_to_string(format!("/proc/{pid}/limits"))?;
    let soft = open_files_of_limits(&limits)?.soft;
    Ok(classify(refused.os_error, &refused.text, open, soft))
}
