use testcontainers::bollard::models::HostConfig;

use crate::postgres::{
    CONFIG_PATH, Durability, ServerSettings, server_command, server_request, usage_micros_of,
    writer_pid_of,
};
use crate::redis::Limits;

#[test]
fn a_server_with_no_settings_runs_as_the_image_does() {
    assert_eq!(server_command(&ServerSettings::default()), ["postgres"]);
}

#[test]
fn an_asynchronous_server_turns_synchronous_commit_off() {
    let settings = ServerSettings {
        durability: Durability::Asynchronous,
        ..ServerSettings::default()
    };

    assert_eq!(
        server_command(&settings),
        ["postgres", "-c", "synchronous_commit=off"]
    );
}

#[test]
fn a_server_with_a_config_reads_it_where_it_is_put_and_the_flag_comes_after_it() {
    let settings = ServerSettings {
        config: Some("shared_buffers = 768MB\n".to_owned()),
        durability: Durability::Asynchronous,
        ..ServerSettings::default()
    };

    assert_eq!(
        server_command(&settings),
        [
            "postgres",
            "-c",
            &format!("config_file={CONFIG_PATH}"),
            "-c",
            "synchronous_commit=off"
        ]
    );
}

fn host_of(settings: ServerSettings) -> HostConfig {
    let request = server_request("postgres-test", settings);
    let mut host = HostConfig::default();
    if let Some(modifier) = request.host_config_modifier() {
        modifier(&mut host);
    }
    host
}

#[test]
fn a_server_with_limits_may_use_that_many_cpus_and_that_much_memory_and_no_swap() {
    let host = host_of(ServerSettings {
        limits: Some(Limits {
            cpus: 2,
            memory_bytes: 3 * 1024 * 1024 * 1024,
        }),
        ..ServerSettings::default()
    });

    assert_eq!(host.nano_cpus, Some(2_000_000_000));
    assert_eq!(host.memory, Some(3_221_225_472));
    assert_eq!(host.memory_swap, Some(3_221_225_472));
}

#[test]
fn a_server_with_no_limits_is_left_to_use_what_the_machine_has() {
    let host = host_of(ServerSettings::default());

    assert_eq!(host.nano_cpus, None);
    assert_eq!(host.memory, None);
    assert_eq!(host.memory_swap, None);
}

#[test]
fn a_config_is_copied_into_the_container_where_the_server_reads_it_and_none_is_copied_otherwise() {
    let with = server_request(
        "postgres-test",
        ServerSettings {
            config: Some("shared_buffers = 768MB\n".to_owned()),
            ..ServerSettings::default()
        },
    );
    let without = server_request("postgres-test", ServerSettings::default());

    let copied: Vec<String> = with
        .copy_to_sources()
        .map(|entry| format!("{entry:?}"))
        .collect();
    assert_eq!(copied.len(), 1);
    assert!(
        copied.iter().all(|entry| entry.contains(CONFIG_PATH)),
        "{copied:?}"
    );
    assert_eq!(without.copy_to_sources().count(), 0);
}

#[test]
fn the_cpu_a_cgroup_used_is_the_usage_line_of_its_cpu_stat() {
    let stat = "usage_usec 123456\nuser_usec 100000\nsystem_usec 23456\nnr_periods 0\n";

    assert_eq!(usage_micros_of(stat), Some(123_456));
}

#[test]
fn a_cpu_stat_without_a_usage_line_or_with_a_usage_that_is_no_number_gives_none() {
    assert_eq!(usage_micros_of("user_usec 1\nsystem_usec 2\n"), None);
    assert_eq!(usage_micros_of("usage_usec lots\n"), None);
    assert_eq!(usage_micros_of(""), None);
}

#[test]
fn the_wal_writer_is_the_process_id_the_server_answered() {
    assert_eq!(writer_pid_of("57\n"), Some(57));
}

#[test]
fn a_server_that_answered_no_row_has_no_wal_writer_to_kill() {
    assert_eq!(writer_pid_of(""), None);
    assert_eq!(writer_pid_of("walwriter\n"), None);
}
