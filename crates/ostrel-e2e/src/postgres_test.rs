use crate::postgres::{CONFIG_PATH, Durability, ServerSettings, server_command};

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
