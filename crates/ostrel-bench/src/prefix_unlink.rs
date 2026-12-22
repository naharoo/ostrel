//! The unlink of the reset: every key under the key prefix of the cluster, by `SCAN` and `UNLINK`, and no other key.

#[derive(Debug, thiserror::Error)]
pub enum UnlinkError {
    #[error("an empty key prefix would unlink every key of the Backend: refused")]
    EmptyPrefix,
    #[error(
        "the key prefix `{0}` does not end in `:` or `-`: it would also unlink the keys of every prefix that begins with it"
    )]
    UndelimitedPrefix(String),
    #[error("the Backend url is not one: {0}")]
    Url(String),
    #[error("the Backend failed the unlink: {0}")]
    Backend(String),
}

/// The keys per `SCAN` page and per `UNLINK`.
const PAGE: usize = 500;

/// `prefix` as a `MATCH` pattern that means only itself, followed by anything.
fn pattern_of(prefix: &str) -> String {
    let mut pattern = String::with_capacity(prefix.len() + 1);
    for character in prefix.chars() {
        if matches!(character, '\\' | '*' | '?' | '[' | ']') {
            pattern.push('\\');
        }
        pattern.push(character);
    }
    pattern.push('*');
    pattern
}

/// Unlinks every key that begins with `prefix` and answers how many it unlinked: no other key is touched, because
/// a key is unlinked only where it begins with the prefix as written, whatever the `MATCH` pattern let through.
pub async fn unlink_prefix(url: &str, prefix: &str) -> Result<u64, UnlinkError> {
    if prefix.is_empty() {
        return Err(UnlinkError::EmptyPrefix);
    }
    if !prefix.ends_with([':', '-']) {
        return Err(UnlinkError::UndelimitedPrefix(prefix.to_owned()));
    }
    ostrel_backend_redis::name_ring_as_process_default_provider();
    let client = redis::Client::open(url).map_err(|error| UnlinkError::Url(error.to_string()))?;
    let mut connection = client
        .get_multiplexed_async_connection()
        .await
        .map_err(|error| UnlinkError::Backend(error.to_string()))?;
    let pattern = pattern_of(prefix);
    let mut cursor: u64 = 0;
    let mut removed: u64 = 0;
    loop {
        let (next, keys): (u64, Vec<String>) = redis::cmd("SCAN")
            .arg(cursor)
            .arg("MATCH")
            .arg(&pattern)
            .arg("COUNT")
            .arg(PAGE)
            .query_async(&mut connection)
            .await
            .map_err(|error| UnlinkError::Backend(error.to_string()))?;
        let mine: Vec<&String> = keys.iter().filter(|key| key.starts_with(prefix)).collect();
        if !mine.is_empty() {
            let gone: u64 = redis::cmd("UNLINK")
                .arg(&mine)
                .query_async(&mut connection)
                .await
                .map_err(|error| UnlinkError::Backend(error.to_string()))?;
            removed += gone;
        }
        if next == 0 {
            return Ok(removed);
        }
        cursor = next;
    }
}

#[cfg(test)]
#[path = "prefix_unlink_test.rs"]
mod prefix_unlink_test;
