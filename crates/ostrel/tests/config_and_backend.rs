//! `ostrel config check` and `ostrel migrate` as a user runs them.

use std::error::Error;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use clap::Parser as _;
use ostrel::cli::Cli;
use ostrel::io::Io;
use ostrel::run::{Exit, run};
use ostrel_config::{ConfigDuration, SecretSource};
use ostrel_registry::op_policy::{
    Cap, CapViolation, ExceedingValue, LimitValue, PolicyField, SourceLayer,
};

#[path = "common/refusing.rs"]
mod refusing;

type Ok = Result<(), Box<dyn Error>>;

/// A node with the in-memory Backend and one gRPC Listener: the smallest config that holds.
const MINIMAL: &str = "\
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
";

/// A config whose every section is wrong in its own way, so one run reports all of them.
const BROKEN: &str = "\
cluster:
  name: \"\"
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:7700
caps:
  max_timeout: 1s
defaults:
  op_policy:
    timeout: 1h
tenancy:
  tenant: nonsense
auth:
  client:
    issuer: https://ostrel.internal.acme.com
    signing_keys_env: OSTREL_TEST_SIGNING_KEYS
";

/// A node whose Redis is a port nothing listens on.
const UNREACHABLE_REDIS: &str = "\
cluster:
  name: test-cluster
backend:
  kind: redis
  redis:
    url_env: OSTREL_TEST_REDIS_URL
    command_timeout: 100ms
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
";

struct Ran {
    exit: Exit,
    out: String,
    err: String,
}

/// Writes `yaml` where only this test reads it.
fn config_file(name: &str, yaml: &str) -> Result<PathBuf, Box<dyn Error>> {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("{name}-{}.yaml", uuid::Uuid::now_v7()));
    std::fs::write(&path, yaml)?;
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
async fn config_check_accepts_the_smallest_config_that_holds() -> Ok {
    let path = config_file("minimal", MINIMAL)?;

    let ran = ostrel(
        &["--config", &path.display().to_string(), "config", "check"],
        &nothing_set,
    )
    .await?;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!(ran.err, "");
    assert_eq!(
        ran.out,
        format!("the cluster config at {} holds\n", path.display())
    );
    Ok(())
}

#[tokio::test]
async fn config_check_accepts_a_quota_that_skips_anonymous_callers_and_says_so_on_the_error_stream()
-> Ok {
    let yaml = format!(
        "{MINIMAL}quotas:\n  - name: per-client\n    ops: [\"acme.*\"]\n    kind: rate\n    key: client.id\n    rate_per_second: 1\n    burst: 1\n"
    );
    let path = config_file("anonymous-quota", &yaml)?;

    let ran = ostrel(
        &["--config", &path.display().to_string(), "config", "check"],
        &nothing_set,
    )
    .await?;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!(
        ran.out,
        format!("the cluster config at {} holds\n", path.display())
    );
    assert_eq!(
        ran.err,
        "warning: quotas[0].key: QUOTA_KEY_ANONYMOUS: quota `per-client` is keyed by who calls: its key is empty for a caller that no client identified and whose user token gives no attribute the key reads, so the quota is left out of that caller's calls; listener `internal` has `require_client_auth: false`\n"
    );
    Ok(())
}

#[tokio::test]
async fn config_check_names_a_config_file_that_is_not_there() -> Ok {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("there-is-no-such-file.yaml");

    let ran = ostrel(
        &["--config", &path.display().to_string(), "config", "check"],
        &nothing_set,
    )
    .await?;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(ran.out, "");
    assert_eq!(
        ran.err,
        format!("cannot read config file `{}`\n", path.display())
    );
    Ok(())
}

/// The cap violations the broken config's `defaults.op_policy.timeout` makes: its own, and the one of the
/// attempt timeout it bounds.
fn over_cap() -> [CapViolation; 2] {
    [
        CapViolation {
            field: PolicyField::Timeout,
            group: None,
            value: ExceedingValue::Set(LimitValue::Duration(ConfigDuration::from_hours(1))),
            cap: Cap::MaxTimeout,
            cap_value: LimitValue::Duration(ConfigDuration::from_secs(1)),
            source: SourceLayer::Cluster,
        },
        CapViolation {
            field: PolicyField::AttemptTimeout,
            group: None,
            value: ExceedingValue::UnsetBoundedBy {
                field: PolicyField::Timeout,
                bound: LimitValue::Duration(ConfigDuration::from_hours(1)),
            },
            cap: Cap::MaxAttemptTimeout,
            cap_value: LimitValue::Duration(ConfigDuration::from_secs(1)),
            source: SourceLayer::Cluster,
        },
    ]
}

#[tokio::test]
async fn config_check_names_every_problem_of_every_section_at_once() -> Ok {
    let path = config_file("broken", BROKEN)?;

    let ran = ostrel(
        &["--config", &path.display().to_string(), "config", "check"],
        &nothing_set,
    )
    .await?;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(ran.out, "");
    let [timeout, attempt_timeout] = over_cap();
    assert_eq!(
        ran.err,
        format!(
            "`cluster.name`: must not be empty\n\
             auth.client.signing_keys: environment variable `OSTREL_TEST_SIGNING_KEYS` is not set\n\
             tenancy.tenant: unknown variable `nonsense`\n\
             {timeout}\n\
             {attempt_timeout}\n"
        )
    );
    Ok(())
}

#[tokio::test]
async fn config_check_without_secrets_leaves_the_references_unread() -> Ok {
    let path = config_file("broken-no-secrets", BROKEN)?;

    let ran = ostrel(
        &[
            "--config",
            &path.display().to_string(),
            "config",
            "check",
            "--no-secrets",
        ],
        &nothing_set,
    )
    .await?;

    assert_eq!(ran.exit, Exit::Failed);
    assert!(
        !ran.err.contains("OSTREL_TEST_SIGNING_KEYS"),
        "{} names no secret reference",
        ran.err
    );
    Ok(())
}

#[tokio::test]
async fn config_check_leaves_the_backend_alone_unless_it_is_asked_to_reach_it() -> Ok {
    let path = config_file("unreachable-redis", UNREACHABLE_REDIS)?;
    let (_held, address) = refusing::refusing()?;
    let url = &|name: &str| {
        (name == "OSTREL_TEST_REDIS_URL").then(|| OsString::from(format!("redis://{address}/")))
    };

    let left_alone = ostrel(
        &["--config", &path.display().to_string(), "config", "check"],
        url,
    )
    .await?;
    let reached = ostrel(
        &[
            "--config",
            &path.display().to_string(),
            "config",
            "check",
            "--with-backend",
        ],
        url,
    )
    .await?;

    assert_eq!(left_alone.exit, Exit::Ok);
    assert_eq!(reached.exit, Exit::Failed);
    assert!(
        reached
            .err
            .starts_with("the backend cannot be reached: cannot connect to Redis: "),
        "{}",
        reached.err
    );
    Ok(())
}

#[tokio::test]
async fn config_check_reaches_a_backend_it_can_reach() -> Ok {
    let path = config_file("minimal-with-backend", MINIMAL)?;

    let ran = ostrel(
        &[
            "--config",
            &path.display().to_string(),
            "config",
            "check",
            "--with-backend",
        ],
        &nothing_set,
    )
    .await?;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!(ran.err, "");
    Ok(())
}

#[tokio::test]
async fn migrate_writes_the_layout_and_says_so_every_time_it_runs() -> Ok {
    let path = config_file("migrate", MINIMAL)?;
    let arguments = ["--config", &path.display().to_string(), "migrate"];

    let first = ostrel(&arguments, &nothing_set).await?;
    let again = ostrel(&arguments, &nothing_set).await?;

    assert_eq!(first.exit, Exit::Ok);
    assert_eq!(first.out, "the backend is at data layout 2\n");
    assert_eq!(again.exit, Exit::Ok);
    assert_eq!(again.out, first.out, "migrating twice migrates once");
    Ok(())
}

#[tokio::test]
async fn migrate_fails_when_the_backend_cannot_be_reached() -> Ok {
    let path = config_file("migrate-unreachable", UNREACHABLE_REDIS)?;
    let (_held, address) = refusing::refusing()?;
    tokio::time::pause();

    let ran = ostrel(
        &["--config", &path.display().to_string(), "migrate"],
        &|name: &str| {
            (name == "OSTREL_TEST_REDIS_URL").then(|| OsString::from(format!("redis://{address}/")))
        },
    )
    .await?;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(ran.out, "");
    assert!(
        ran.err
            .starts_with("the backend cannot be reached: cannot connect to Redis: "),
        "{}",
        ran.err
    );
    Ok(())
}

#[tokio::test]
async fn migrate_refuses_a_config_it_would_not_check() -> Ok {
    let path = config_file("migrate-broken", BROKEN)?;

    let ran = ostrel(
        &["--config", &path.display().to_string(), "migrate"],
        &nothing_set,
    )
    .await?;

    assert_eq!(ran.exit, Exit::Failed);
    assert!(
        ran.err.contains("`cluster.name`: must not be empty"),
        "{} reports the broken config",
        ran.err
    );
    Ok(())
}
