use super::{EngineError, engine_line};

const IMAGE: &str = "valkey/valkey:8.0-alpine";

#[test]
fn a_valkey_names_its_own_version_and_not_the_redis_it_pretends_to_be() {
    let report = "# Server\r\nredis_version:7.2.4\r\nserver_name:valkey\r\nvalkey_version:8.0.6\r\nos:Linux\r\n";

    assert_eq!(
        engine_line(IMAGE, report).unwrap(),
        "backend engine: valkey/valkey:8.0-alpine, valkey_version 8.0.6"
    );
}

#[test]
fn a_redis_names_its_redis_version() {
    let report = "# Server\r\nredis_version:7.0.15\r\nos:Linux\r\n";

    assert_eq!(
        engine_line("redis:7.0-alpine", report).unwrap(),
        "backend engine: redis:7.0-alpine, redis_version 7.0.15"
    );
}

#[test]
fn a_report_that_names_no_version_is_refused_and_not_told_as_unknown() {
    for report in [
        "",
        "# Server\r\nos:Linux\r\n",
        "# Server\r\nvalkey_version:\r\n",
    ] {
        assert_eq!(
            engine_line(IMAGE, report),
            Err(EngineError::NoVersion),
            "{report:?}"
        );
    }
    assert_eq!(
        EngineError::NoVersion.to_string(),
        "the INFO server report names neither `valkey_version` nor `redis_version`: the engine is not known"
    );
}
