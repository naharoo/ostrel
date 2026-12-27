//! The engine the benchmarks run against, told in the header of a run: its image and the version its own `INFO` names.

/// Why an `INFO server` report does not name an engine.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EngineError {
    #[error(
        "the INFO server report names neither `valkey_version` nor `redis_version`: the engine is not known"
    )]
    NoVersion,
}

/// The version `field` names in `report`, if it names one.
fn field_of<'a>(report: &'a str, field: &str) -> Option<&'a str> {
    report
        .lines()
        .find_map(|line| line.trim().strip_prefix(field)?.strip_prefix(':'))
        .map(str::trim)
        .filter(|version| !version.is_empty())
}

/// The line that tells which engine `image` is and which version the server in it reports: a Valkey names its own
/// `valkey_version` beside the `redis_version` it answers for compatibility, and the first is the engine's.
///
/// # Errors
///
/// A report that names neither version.
pub fn engine_line(image: &str, info_server: &str) -> Result<String, EngineError> {
    let (field, version) = ["valkey_version", "redis_version"]
        .into_iter()
        .find_map(|field| field_of(info_server, field).map(|version| (field, version)))
        .ok_or(EngineError::NoVersion)?;
    Ok(format!("backend engine: {image}, {field} {version}"))
}

#[cfg(test)]
#[path = "engine_test.rs"]
mod engine_test;
