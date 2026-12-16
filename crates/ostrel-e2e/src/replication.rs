//! What `INFO replication` and `WAIT` say, read as the failover scenarios need it.

/// The value of `name` in the text of `INFO replication`: absent where the report has no such line.
pub fn info_field<'a>(info: &'a str, name: &str) -> Option<&'a str> {
    info.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key == name).then(|| value.trim())
    })
}

/// Whether the replica that printed `info` has its link to its primary up.
pub fn link_is_up(info: &str) -> bool {
    info_field(info, "master_link_status") == Some("up")
}

/// How many replicas the primary that printed `info` has connected: nothing where it prints no count.
pub fn connected_replicas(info: &str) -> Option<u64> {
    info_field(info, "connected_slaves")?.parse().ok()
}

/// Whether the server that printed `info` is a primary.
pub fn is_primary(info: &str) -> bool {
    info_field(info, "role") == Some("master")
}

/// How many replicas acknowledged the writes of the connection that sent `SET` and `WAIT`, from what the CLI printed
/// for the `WAIT`: the last line.
pub fn acknowledged(printed: &str) -> Option<u64> {
    printed
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())?
        .parse()
        .ok()
}

#[cfg(test)]
#[path = "replication_test.rs"]
mod replication_test;
