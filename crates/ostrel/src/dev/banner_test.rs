use ostrel_config::BackendKind;

use super::*;
use crate::dev::settings::{ConfigSource, DevSettings, IgnoredSection};

#[test]
fn the_banner_of_the_built_in_settings_says_what_is_open_and_where() {
    assert_eq!(
        text(&DevSettings::built_in()),
        "\
================================================================================
OSTREL DEV MODE. THIS NODE IS NOT SECURE: DO NOT LET ANYONE ELSE REACH IT.
================================================================================
- Any client_id obtains an access token with no credentials, and a caller with
  no token at all is the client `dev`.
- An op that defines no authorization rule allows every call, every responder
  registration and every cancel.
- The control port accepts any bearer token, as an admin.
- A user token is read without checking its signature, its expiry or its
  issuer: whoever sends one is the user its `sub` names, or the user the
  `auth.user` issuer its `iss` names maps its claims to.
- The Backend is in memory and belongs to this process: nothing survives a
  restart, and no second node can share it.
- Listening on loopback only:
    listener `dev`       127.0.0.1:7700
    listener `dev-http`  127.0.0.1:7710
    control              127.0.0.1:7790
    ops                  127.0.0.1:9090
- Config: the built-in dev config.
================================================================================
"
    );
}

#[test]
fn the_banner_names_the_config_file_and_what_it_ignored_from_it() {
    let mut settings = DevSettings::built_in();
    settings.source = ConfigSource::File("/etc/ostrel/ostrel.yaml".into());
    settings.ignored = vec![
        IgnoredSection::BackendKind(BackendKind::Redis),
        IgnoredSection::BackendRedis,
        IgnoredSection::AuthClient,
    ];

    assert_eq!(
        text(&settings),
        "\
================================================================================
OSTREL DEV MODE. THIS NODE IS NOT SECURE: DO NOT LET ANYONE ELSE REACH IT.
================================================================================
- Any client_id obtains an access token with no credentials, and a caller with
  no token at all is the client `dev`.
- An op that defines no authorization rule allows every call, every responder
  registration and every cancel.
- The control port accepts any bearer token, as an admin.
- A user token is read without checking its signature, its expiry or its
  issuer: whoever sends one is the user its `sub` names, or the user the
  `auth.user` issuer its `iss` names maps its claims to.
- The Backend is in memory and belongs to this process: nothing survives a
  restart, and no second node can share it.
- Listening on loopback only:
    listener `dev`       127.0.0.1:7700
    listener `dev-http`  127.0.0.1:7710
    control              127.0.0.1:7790
    ops                  127.0.0.1:9090
- Config: the file `/etc/ostrel/ostrel.yaml`.
- Ignored from it, so none of what they protect applies here:
    backend.kind: redis, backend.redis, auth.client
================================================================================
"
    );
}

#[test]
fn the_banner_names_every_listener_of_the_config_and_aligns_their_addresses() {
    let mut settings = DevSettings::built_in();
    let mut second = settings.config.listeners[0].clone();
    second.name = "second".to_owned();
    second.bind = "localhost:7701".parse().expect("the address parses");
    settings.config.listeners.push(second);

    assert_eq!(
        text(&settings),
        "\
================================================================================
OSTREL DEV MODE. THIS NODE IS NOT SECURE: DO NOT LET ANYONE ELSE REACH IT.
================================================================================
- Any client_id obtains an access token with no credentials, and a caller with
  no token at all is the client `dev`.
- An op that defines no authorization rule allows every call, every responder
  registration and every cancel.
- The control port accepts any bearer token, as an admin.
- A user token is read without checking its signature, its expiry or its
  issuer: whoever sends one is the user its `sub` names, or the user the
  `auth.user` issuer its `iss` names maps its claims to.
- The Backend is in memory and belongs to this process: nothing survives a
  restart, and no second node can share it.
- Listening on loopback only:
    listener `dev`       127.0.0.1:7700
    listener `dev-http`  127.0.0.1:7710
    listener `second`    localhost:7701
    control              127.0.0.1:7790
    ops                  127.0.0.1:9090
- Config: the built-in dev config.
================================================================================
"
    );
}

#[test]
fn a_control_port_the_flag_opened_to_the_network_is_named_in_the_banner() {
    let settings =
        DevSettings::built_in().with_control_bind("0.0.0.0:7791".parse().expect("an address"));

    assert_eq!(
        text(&settings),
        "\
================================================================================
OSTREL DEV MODE. THIS NODE IS NOT SECURE: DO NOT LET ANYONE ELSE REACH IT.
================================================================================
- Any client_id obtains an access token with no credentials, and a caller with
  no token at all is the client `dev`.
- An op that defines no authorization rule allows every call, every responder
  registration and every cancel.
- The control port accepts any bearer token, as an admin.
- A user token is read without checking its signature, its expiry or its
  issuer: whoever sends one is the user its `sub` names, or the user the
  `auth.user` issuer its `iss` names maps its claims to.
- The Backend is in memory and belongs to this process: nothing survives a
  restart, and no second node can share it.
- THE CONTROL PORT IS OPEN TO THE NETWORK: `--control-bind` put it on
  0.0.0.0:7791, so whoever reaches that address is an admin of this node and
  has its login-less UI.
- Listening on loopback only, except the control port:
    listener `dev`       127.0.0.1:7700
    listener `dev-http`  127.0.0.1:7710
    control              0.0.0.0:7791
    ops                  127.0.0.1:9090
- Config: the built-in dev config.
================================================================================
"
    );
}

#[test]
fn a_control_bind_on_loopback_changes_the_address_in_the_banner_and_nothing_else() {
    let settings =
        DevSettings::built_in().with_control_bind("127.0.0.1:7791".parse().expect("an address"));

    assert_eq!(
        text(&settings),
        text(&DevSettings::built_in()).replace("127.0.0.1:7790", "127.0.0.1:7791")
    );
}

#[test]
fn a_data_port_the_flag_opened_to_the_network_is_named_in_the_banner() {
    let settings = DevSettings::built_in()
        .with_data_bind("0.0.0.0:7701".parse().expect("an address"))
        .expect("the built-in config has one gRPC Listener");
    let shown = text(&settings);

    assert!(
        shown.contains(
            "- THE DATA PORT IS OPEN TO THE NETWORK: `--data-bind` put the gRPC Listener `dev` on\n  0.0.0.0:7701, so whoever reaches that address can call every op as any\n  client, with no credentials.\n"
        ),
        "{shown}"
    );
    assert!(
        shown.contains("- Listening on loopback only, except the data port:\n"),
        "{shown}"
    );
    assert!(
        shown.contains("    listener `dev`       0.0.0.0:7701\n"),
        "{shown}"
    );
}

#[test]
fn both_ports_the_flags_opened_are_named_in_the_banner_and_the_heading() {
    let settings = DevSettings::built_in()
        .with_control_bind("0.0.0.0:7791".parse().expect("an address"))
        .with_data_bind("0.0.0.0:7701".parse().expect("an address"))
        .expect("the built-in config has one gRPC Listener");
    let shown = text(&settings);

    assert!(
        shown.contains("THE CONTROL PORT IS OPEN TO THE NETWORK"),
        "{shown}"
    );
    assert!(
        shown.contains("THE DATA PORT IS OPEN TO THE NETWORK"),
        "{shown}"
    );
    assert!(
        shown
            .contains("- Listening on loopback only, except the control port and the data port:\n"),
        "{shown}"
    );
}
