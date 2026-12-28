use crate::ShardIndex;

pub(crate) fn tag(shard: ShardIndex, inner: &str) -> String {
    format!("{shard}:{inner}")
}

pub(crate) fn untag(tagged: &str) -> Option<(ShardIndex, &str)> {
    let (shard, inner) = tagged.split_once(':')?;
    if shard.is_empty()
        || !shard.bytes().all(|byte| byte.is_ascii_digit())
        || (shard.len() > 1 && shard.starts_with('0'))
    {
        return None;
    }
    Some((ShardIndex::new(shard.parse().ok()?), inner))
}

#[cfg(test)]
#[path = "tagged_test.rs"]
mod tagged_test;
