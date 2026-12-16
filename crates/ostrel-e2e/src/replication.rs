//! What `INFO replication` and `WAIT` say, read as the failover scenarios need it.

/// The value of `name` in the text of `INFO replication`: absent where the report has no such line.
pub fn info_field<'a>(info: &'a str, name: &str) -> Option<&'a str> {
    let _ = (info, name);
    None
}

/// Whether the replica that printed `info` has its link to its primary up.
pub fn link_is_up(info: &str) -> bool {
    let _ = info;
    false
}

/// How many replicas the primary that printed `info` has connected: nothing where it prints no count.
pub fn connected_replicas(info: &str) -> Option<u64> {
    let _ = info;
    None
}

/// Whether the server that printed `info` is a primary.
pub fn is_primary(info: &str) -> bool {
    let _ = info;
    false
}

/// How many replicas acknowledged the writes of the connection that sent `SET` and `WAIT`, from what the CLI printed
/// for the `WAIT`: the last line.
pub fn acknowledged(printed: &str) -> Option<u64> {
    let _ = printed;
    None
}

#[cfg(test)]
#[path = "replication_test.rs"]
mod replication_test;
