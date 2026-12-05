use ostrel_backend::types::GroupLimits;

/// What `admit` is told of a call's group limits, which the call keeps for the claims that look them up per
/// group: JSON of the default limit as `d` and the limits of groups as `g`, each only when there is one, and
/// nothing at all for a call whose groups are not limited.
pub(crate) fn encode(limits: &GroupLimits) -> String {
    if limits.is_unlimited() {
        return String::new();
    }
    let mut encoded = serde_json::Map::new();
    if let Some(limit) = limits.default_limit() {
        encoded.insert("d".to_owned(), limit.get().into());
    }
    let groups: serde_json::Map<String, serde_json::Value> = limits
        .per_group()
        .map(|(group, limit)| (group.to_string(), limit.get().into()))
        .collect();
    if !groups.is_empty() {
        encoded.insert("g".to_owned(), groups.into());
    }
    serde_json::Value::Object(encoded).to_string()
}

#[cfg(test)]
#[path = "group_limits_test.rs"]
mod group_limits_test;
