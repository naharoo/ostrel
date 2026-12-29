use crate::{BackendError, Result};

pub(crate) fn agreed_layout(found: &[Option<u32>]) -> Result<Option<u32>> {
    let Some(first) = found.first() else {
        return Ok(None);
    };
    if found.iter().all(|layout| layout == first) {
        return Ok(*first);
    }
    let shards: Vec<String> = found
        .iter()
        .enumerate()
        .map(|(shard, layout)| match layout {
            Some(version) => format!("shard {shard} has layout {version}"),
            None => format!("shard {shard} has none"),
        })
        .collect();
    Err(BackendError::Invalid {
        detail: format!("the shards do not share one layout: {}", shards.join(", ")),
    })
}

#[cfg(test)]
#[path = "layout_agreement_test.rs"]
mod layout_agreement_test;
