use crate::ShardIndex;

pub(crate) fn tag(shard: ShardIndex, inner: &str) -> String {
    let _ = (shard, inner);
    unimplemented!()
}

pub(crate) fn untag(tagged: &str) -> Option<(ShardIndex, &str)> {
    let _ = tagged;
    unimplemented!()
}

#[cfg(test)]
#[path = "tagged_test.rs"]
mod tagged_test;
