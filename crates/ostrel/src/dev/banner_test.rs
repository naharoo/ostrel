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
