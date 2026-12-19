use super::*;

use crate::polyglot::participants::{caller_arguments, responder_arguments};

const ENDPOINT: &str = "http://127.0.0.1:4455";
const CLIENT: &str = "matrix-client";
const SECRET: &str = "matrix-secret";

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|word| (*word).to_owned()).collect()
}

#[test]
fn a_responder_fixture_reads_the_command_line_the_matrix_writes() {
    let parsed =
        ResponderFixtureArgs::parse(responder_arguments(ENDPOINT, CLIENT, SECRET, "matrix-a"));

    assert_eq!(
        parsed,
        Ok(ResponderFixtureArgs {
            endpoint: ENDPOINT.to_owned(),
            client_id: CLIENT.to_owned(),
            secret: SECRET.to_owned(),
            group: "matrix-a".to_owned(),
        })
    );
}

#[test]
fn a_caller_fixture_reads_the_command_line_the_matrix_writes_for_every_exchange() {
    for exchange in Exchange::ALL {
        let parsed = CallerFixtureArgs::parse(caller_arguments(ENDPOINT, CLIENT, SECRET, exchange));

        assert_eq!(
            parsed,
            Ok(CallerFixtureArgs {
                endpoint: ENDPOINT.to_owned(),
                client_id: CLIENT.to_owned(),
                secret: SECRET.to_owned(),
                exchange,
            })
        );
    }
}

#[test]
fn a_responder_fixture_refuses_a_command_line_without_its_group() {
    let parsed = ResponderFixtureArgs::parse(words(&[
        "--endpoint",
        ENDPOINT,
        "--client-id",
        CLIENT,
        "--secret",
        SECRET,
    ]));

    assert_eq!(parsed, Err(ArgsError::Missing("--group")));
    assert_eq!(
        parsed.unwrap_err().to_string(),
        "a matrix fixture needs `--group`"
    );
}

#[test]
fn a_caller_fixture_refuses_a_command_line_without_its_exchange() {
    let parsed = CallerFixtureArgs::parse(words(&[
        "--endpoint",
        ENDPOINT,
        "--client-id",
        CLIENT,
        "--secret",
        SECRET,
    ]));

    assert_eq!(parsed, Err(ArgsError::Missing("--exchange")));
}

#[test]
fn a_fixture_refuses_a_command_line_without_its_endpoint_its_client_or_its_secret() {
    assert_eq!(
        CallerFixtureArgs::parse(words(&[
            "--client-id",
            CLIENT,
            "--secret",
            SECRET,
            "--exchange",
            "channel"
        ])),
        Err(ArgsError::Missing("--endpoint"))
    );
    assert_eq!(
        CallerFixtureArgs::parse(words(&[
            "--endpoint",
            ENDPOINT,
            "--secret",
            SECRET,
            "--exchange",
            "channel"
        ])),
        Err(ArgsError::Missing("--client-id"))
    );
    assert_eq!(
        CallerFixtureArgs::parse(words(&[
            "--endpoint",
            ENDPOINT,
            "--client-id",
            CLIENT,
            "--exchange",
            "channel"
        ])),
        Err(ArgsError::Missing("--secret"))
    );
}

#[test]
fn a_fixture_refuses_an_argument_it_does_not_know() {
    let parsed = CallerFixtureArgs::parse(words(&["--group", "matrix-a"]));

    assert_eq!(parsed, Err(ArgsError::Unknown("--group".to_owned())));
    assert_eq!(
        parsed.unwrap_err().to_string(),
        "`--group` is not an argument of a matrix fixture"
    );
}

#[test]
fn a_fixture_refuses_an_argument_without_a_value() {
    let parsed = ResponderFixtureArgs::parse(words(&["--endpoint"]));

    assert_eq!(parsed, Err(ArgsError::NoValue("--endpoint".to_owned())));
    assert_eq!(
        parsed.unwrap_err().to_string(),
        "`--endpoint` needs a value"
    );
}

#[test]
fn a_caller_fixture_refuses_an_exchange_that_is_no_exchange_of_the_matrix() {
    let parsed = CallerFixtureArgs::parse(words(&[
        "--endpoint",
        ENDPOINT,
        "--client-id",
        CLIENT,
        "--secret",
        SECRET,
        "--exchange",
        "duplex",
    ]));

    assert_eq!(
        parsed.unwrap_err().to_string(),
        "`duplex` is no exchange of the matrix"
    );
}
