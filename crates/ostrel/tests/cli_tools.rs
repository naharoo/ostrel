//! The subcommands that need neither a config file nor a Backend, as a user runs them: `version`, `keygen`,
//! `secret hash`, and the global flags and usage errors every subcommand shares.

use std::error::Error;
use std::io;
use std::path::PathBuf;

use clap::Parser as _;
use ostrel::cli::{Cli, LogFormat, LogLevel};
use ostrel::io::Io;
use ostrel::run::{Exit, run};
use ostrel_config::SecretSource;
use serde_json::Value;

/// What a test of these answers when a fixture of it cannot be built; every test fails with it.
type Ok = Result<(), Box<dyn Error>>;

/// What a run of the binary left behind: its exit and the two streams it wrote.
struct Ran {
    exit: Exit,
    out: String,
    err: String,
}

async fn ostrel(args: &[&str], input: &str) -> Result<Ran, Box<dyn Error>> {
    let cli = Cli::try_parse_from(std::iter::once("ostrel").chain(args.iter().copied()))?;
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut input = input.as_bytes();
    let mut io = Io {
        out: &mut out,
        err: &mut err,
        input: &mut input,
        secrets: SecretSource {
            env_var: &|_| None,
            read_file: &|_| Err(io::Error::other("no secret files in these tests")),
        },
    };
    let exit = run(&cli, &mut io).await;
    Ok(Ran {
        exit,
        out: String::from_utf8(out)?,
        err: String::from_utf8(err)?,
    })
}

impl Ran {
    fn printed(&self) -> Result<Value, Box<dyn Error>> {
        Ok(serde_json::from_str(&self.out)?)
    }
}

#[test]
fn the_config_path_defaults_to_the_mounted_config_map() -> Ok {
    let cli = Cli::try_parse_from(["ostrel", "version"])?;

    assert_eq!(cli.config, PathBuf::from("/etc/ostrel/ostrel.yaml"));
    assert_eq!(cli.log_format, LogFormat::Json);
    assert_eq!(cli.log_level, LogLevel::Info);
    Ok(())
}

#[test]
fn the_global_flags_are_read_from_their_own_names() -> Ok {
    let cli = Cli::try_parse_from([
        "ostrel",
        "--config",
        "/tmp/ostrel.yaml",
        "--log-format",
        "text",
        "--log-level",
        "debug",
        "version",
    ])?;

    assert_eq!(cli.config, PathBuf::from("/tmp/ostrel.yaml"));
    assert_eq!(cli.log_format, LogFormat::Text);
    assert_eq!(cli.log_level, LogLevel::Debug);
    Ok(())
}

#[test]
fn a_subcommand_the_binary_does_not_have_is_a_usage_error() {
    let error = Cli::try_parse_from(["ostrel", "frobnicate"])
        .expect_err("there is no frobnicate subcommand");

    assert_eq!(error.exit_code(), 2);
}

#[test]
fn no_subcommand_at_all_is_a_usage_error() {
    let error = Cli::try_parse_from(["ostrel"]).expect_err("a subcommand is required");

    assert_eq!(error.exit_code(), 2);
}

#[tokio::test]
async fn version_prints_the_binary_the_gateway_protocol_and_the_sdk_window() -> Ok {
    let ran = ostrel(&["version"], "").await?;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!(ran.err, "");
    let report = ran.printed()?;
    assert_eq!(report["binary"], Value::from(env!("CARGO_PKG_VERSION")));
    assert_eq!(
        report["gateway_protocols"],
        Value::from(vec!["ostrel.gateway.v1"])
    );
    assert_eq!(
        report["sdks"]["release"],
        Value::from(env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(report["sdks"]["oldest_supported"], Value::from("0.0"));
    assert_eq!(report["sdks"]["oldest_served"], Value::from("0.0"));
    Ok(())
}

#[tokio::test]
async fn keygen_prints_an_ed25519_signing_keys_document_by_default() -> Ok {
    let ran = ostrel(&["keygen", "--kind", "signing"], "").await?;

    assert_eq!(ran.exit, Exit::Ok);
    let document = ran.printed()?;
    let key = &document["keys"][0];
    assert_eq!(key["status"], Value::from("active"));
    assert_eq!(key["jwk"]["kty"], Value::from("OKP"));
    assert_eq!(key["jwk"]["crv"], Value::from("Ed25519"));
    assert!(key["jwk"]["d"].is_string(), "the private key is printed");
    assert!(key["kid"].is_string(), "the key names itself");
    Ok(())
}

#[tokio::test]
async fn keygen_prints_a_p256_signing_key_when_es256_is_asked_for() -> Ok {
    let ran = ostrel(&["keygen", "--kind", "signing", "--alg", "ES256"], "").await?;

    assert_eq!(ran.exit, Exit::Ok);
    let key = ran.printed()?["keys"][0].clone();
    assert_eq!(key["jwk"]["kty"], Value::from("EC"));
    assert_eq!(key["jwk"]["crv"], Value::from("P-256"));
    Ok(())
}

#[tokio::test]
async fn keygen_prints_a_payload_keys_document_with_one_active_master_key() -> Ok {
    let ran = ostrel(&["keygen", "--kind", "payload"], "").await?;

    assert_eq!(ran.exit, Exit::Ok);
    let key = ran.printed()?["keys"][0].clone();
    assert_eq!(key["status"], Value::from("active"));
    let id = key["id"].as_str().expect("the master key names itself");
    assert!(id.starts_with("pk-"), "{id} names a payload key");
    assert!(key["key"].is_string(), "the master key is printed");
    Ok(())
}

#[tokio::test]
async fn keygen_refuses_a_signing_algorithm_for_a_payload_key() -> Ok {
    let ran = ostrel(&["keygen", "--kind", "payload", "--alg", "ES256"], "").await?;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(ran.out, "");
    assert_eq!(
        ran.err,
        "--alg names the algorithm of a signing key; a payload key has none\n"
    );
    Ok(())
}

#[tokio::test]
async fn secret_hash_prints_the_argon2id_hash_of_what_it_read() -> Ok {
    let ran = ostrel(&["secret", "hash"], "s3cr3t\n").await?;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!(ran.err, "");
    let printed = ran.out.trim_end().to_owned();
    assert!(
        printed.starts_with("$argon2id$v=19$"),
        "{printed} is a PHC string"
    );
    assert_eq!(ran.out, format!("{printed}\n"));
    Ok(())
}

#[tokio::test]
async fn secret_hash_refuses_an_empty_secret() -> Ok {
    let ran = ostrel(&["secret", "hash"], "\n").await?;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(ran.out, "");
    assert_eq!(ran.err, "the secret read from stdin is empty\n");
    Ok(())
}

#[tokio::test]
async fn secret_hash_keeps_every_character_but_the_line_ending_it_was_given() -> Ok {
    let ran = ostrel(&["secret", "hash"], " spaced secret \r\n").await?;
    let hashed = ran.out.trim_end().to_owned();

    assert_eq!(ran.exit, Exit::Ok);
    assert!(
        ostrel_auth::client::ClientSecretHash::parse(&hashed)
            .expect("the printed hash parses")
            .verify(&ostrel_auth::client::ClientSecret::new(
                " spaced secret ".to_owned()
            )),
        "the hash is of the secret without its line ending"
    );
    Ok(())
}
