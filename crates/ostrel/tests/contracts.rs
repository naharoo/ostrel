//! `ostrel contract check` and `ostrel contract push` as a user runs them.

use std::error::Error;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use clap::Parser as _;
use ostrel::cli::Cli;
use ostrel::io::Io;
use ostrel::run::{Exit, run};
use ostrel_config::SecretSource;

#[path = "common/refusing.rs"]
mod refusing;

type Ok = Result<(), Box<dyn Error>>;

const PACKAGE: &str = "acme.orders.v1";

struct Ran {
    exit: Exit,
    out: String,
    err: String,
}

fn contracts() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/contracts")
        .display()
        .to_string()
}

fn protos() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../proto")
        .display()
        .to_string()
}

fn orders_proto() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/contracts/acme/orders/v1/orders.proto")
        .display()
        .to_string()
}

fn config_file(test: &str) -> Result<PathBuf, Box<dyn Error>> {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("contracts-{test}-{}.yaml", uuid::Uuid::now_v7()));
    std::fs::write(
        &path,
        "\
cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:7700
    require_client_auth: false
auth:
  user:
    issuers:
      - name: corp
        issuer: https://idp.acme.com
        audiences: [ostrel-api]
",
    )?;
    Ok(path)
}

async fn ostrel(
    args: &[&str],
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<Ran, Box<dyn Error>> {
    let cli = Cli::try_parse_from(std::iter::once("ostrel").chain(args.iter().copied()))?;
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut input = &b""[..];
    let mut io = Io {
        out: &mut out,
        err: &mut err,
        input: &mut input,
        secrets: SecretSource {
            env_var: env,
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

fn nothing_set(_: &str) -> Option<OsString> {
    None
}

#[tokio::test]
async fn contract_check_offline_answers_what_the_config_makes_of_the_contract() -> Ok {
    let config = config_file("answers")?;

    let ran = ostrel(
        &[
            "--config",
            &config.display().to_string(),
            "contract",
            "check",
            "--offline",
            "--package",
            PACKAGE,
            "--proto-path",
            &contracts(),
            "--proto-path",
            &protos(),
            &orders_proto(),
        ],
        &nothing_set,
    )
    .await?;

    assert_eq!(ran.exit, Exit::Ok, "{}", ran.err);
    assert_eq!(ran.err, "");
    assert!(
        ran.out.starts_with("sha256:"),
        "{} names the content hash the registry gave it",
        ran.out
    );
    Ok(())
}

fn warned_proto() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/contracts/acme/warned/v1/warned.proto")
        .display()
        .to_string()
}

#[tokio::test]
async fn contract_check_offline_writes_its_warnings_to_the_error_stream_and_keeps_the_output_to_the_answer()
-> Ok {
    let config = config_file("warns")?;

    let ran = ostrel(
        &[
            "--config",
            &config.display().to_string(),
            "contract",
            "check",
            "--offline",
            "--package",
            "acme.warned.v1",
            "--proto-path",
            &contracts(),
            "--proto-path",
            &protos(),
            &warned_proto(),
        ],
        &nothing_set,
    )
    .await?;

    assert_eq!(ran.exit, Exit::Ok, "{}", ran.err);
    assert_eq!(
        ran.err,
        "warning: acme.warned.v1.Orders/Create#ostrel.op.max_redeliveries: REDELIVERIES_ALO_ONLY: `max_redeliveries` is ignored with `AT_MOST_ONCE` delivery\n"
    );
    assert!(ran.out.starts_with("sha256:"), "{}", ran.out);
    assert!(!ran.out.contains("warning"), "{}", ran.out);
    Ok(())
}

#[tokio::test]
async fn contract_check_offline_refuses_a_contract_the_files_do_not_hold() -> Ok {
    let config = config_file("refuses")?;

    let ran = ostrel(
        &[
            "--config",
            &config.display().to_string(),
            "contract",
            "check",
            "--offline",
            "--package",
            "acme.shipping.v1",
            "--proto-path",
            &contracts(),
            "--proto-path",
            &protos(),
            &orders_proto(),
        ],
        &nothing_set,
    )
    .await?;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(ran.out, "");
    assert!(
        ran.err.contains("acme.shipping.v1"),
        "{} names the package that was asked for",
        ran.err
    );
    Ok(())
}

#[tokio::test]
async fn a_contract_push_without_a_token_says_which_variable_it_is_read_from() -> Ok {
    let ran = ostrel(
        &[
            "contract",
            "push",
            "--control",
            "http://127.0.0.1:7790",
            "--package",
            PACKAGE,
            "--proto-path",
            &contracts(),
            "--proto-path",
            &protos(),
            &orders_proto(),
        ],
        &nothing_set,
    )
    .await?;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(
        ran.err,
        "a contract push needs a bearer token in the `OSTREL_CONTROL_TOKEN` environment variable\n"
    );
    Ok(())
}

#[tokio::test]
async fn a_contract_push_to_a_control_plane_that_is_not_there_names_the_endpoint() -> Ok {
    let (_held, address) = refusing::refusing()?;
    let control = format!("http://{address}");
    let ran = ostrel(
        &[
            "contract",
            "push",
            "--control",
            &control,
            "--package",
            PACKAGE,
            "--proto-path",
            &contracts(),
            "--proto-path",
            &protos(),
            &orders_proto(),
        ],
        &|name| (name == "OSTREL_CONTROL_TOKEN").then(|| OsString::from("a-bearer-token")),
    )
    .await?;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(
        ran.err,
        format!("the control plane at `{control}/api/v1/contracts:push` cannot be reached\n")
    );
    Ok(())
}

#[test]
fn a_contract_subcommand_that_is_neither_offline_nor_given_a_cluster_is_a_usage_error() {
    let error = Cli::try_parse_from([
        "ostrel",
        "contract",
        "check",
        "--package",
        PACKAGE,
        &orders_proto(),
    ])
    .expect_err("a check reaches a cluster or is offline");

    assert_eq!(error.exit_code(), 2);
}

#[test]
fn a_contract_subcommand_takes_at_least_one_file() {
    let error = Cli::try_parse_from([
        "ostrel",
        "contract",
        "check",
        "--offline",
        "--package",
        PACKAGE,
    ])
    .expect_err("a contract is checked against files");

    assert_eq!(error.exit_code(), 2);
}
