use super::*;

#[test]
fn a_command_that_succeeded_leaves_the_process_with_zero() {
    assert_eq!(Exit::Ok.code(), 0);
}

#[test]
fn a_command_that_failed_leaves_the_process_with_one() {
    assert_eq!(Exit::Failed.code(), 1);
}

#[test]
fn a_refusal_is_the_only_thing_a_failing_command_writes() {
    let mut err = Vec::new();

    let exit = refuse(&mut err, &"the backend is unreachable");

    assert_eq!(exit, Exit::Failed);
    assert_eq!(err, b"the backend is unreachable\n");
}

#[test]
fn a_refusal_that_cannot_be_written_still_fails_the_command() {
    struct Closed;

    impl Write for Closed {
        fn write(&mut self, _bytes: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("the stream is closed"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("the stream is closed"))
        }
    }

    assert_eq!(refuse(&mut Closed, &"nobody reads this"), Exit::Failed);
}

fn io_over<'a>(
    out: &'a mut Vec<u8>,
    err: &'a mut Vec<u8>,
    input: &'a mut &[u8],
    secrets: ostrel_config::SecretSource<'a>,
) -> Io<'a> {
    Io {
        out,
        err,
        input,
        secrets,
    }
}

fn no_secrets() -> ostrel_config::SecretSource<'static> {
    ostrel_config::SecretSource {
        env_var: &|_| None,
        read_file: &|_| Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
    }
}

#[test]
fn the_warnings_of_a_contract_go_to_the_error_stream_and_its_summary_to_the_output_stream() {
    let (mut out, mut err, mut input) = (Vec::new(), Vec::new(), &b""[..]);
    let mut io = io_over(&mut out, &mut err, &mut input, no_secrets());

    let exit = contract_answered(
        &mut io,
        Ok::<_, ContractRefused>(ContractAnswer {
            line: "sha256:abc: first revision".to_owned(),
            warnings: vec!["warning: a: B: c".to_owned(), "warning: d: E: f".to_owned()],
        }),
    );

    assert_eq!(exit, Exit::Ok);
    assert_eq!(out, b"sha256:abc: first revision\n");
    assert_eq!(err, b"warning: a: B: c\nwarning: d: E: f\n");
}

#[test]
fn a_contract_without_warnings_writes_nothing_to_the_error_stream() {
    let (mut out, mut err, mut input) = (Vec::new(), Vec::new(), &b""[..]);
    let mut io = io_over(&mut out, &mut err, &mut input, no_secrets());

    let exit = contract_answered(
        &mut io,
        Ok::<_, ContractRefused>(ContractAnswer {
            line: "sha256:abc: no change".to_owned(),
            warnings: vec![],
        }),
    );

    assert_eq!(exit, Exit::Ok);
    assert_eq!(out, b"sha256:abc: no change\n");
    assert_eq!(err, b"");
}

#[test]
fn a_refused_contract_writes_its_refusal_to_the_error_stream_alone() {
    let (mut out, mut err, mut input) = (Vec::new(), Vec::new(), &b""[..]);
    let mut io = io_over(&mut out, &mut err, &mut input, no_secrets());

    let exit = contract_answered(&mut io, Err::<ContractAnswer, _>(ContractRefused::NoToken));

    assert_eq!(exit, Exit::Failed);
    assert_eq!(out, b"");
    assert_eq!(
        err,
        b"a contract push needs a bearer token in the `OSTREL_TOKEN` environment variable\n"
    );
}

#[tokio::test(start_paused = true)]
async fn migrate_attempts_a_first_connection_five_times_over_thirty_seconds_before_it_gives_up() {
    let (_held, address) = crate::test_support::refusing();
    let dir = tempfile::tempdir().expect("a directory of the test's own");
    let path = dir.path().join("ostrel.yaml");
    std::fs::write(
        &path,
        "\
cluster:
  name: test-cluster
backend:
  kind: postgres
  postgres:
    url_env: OSTREL_POSTGRES_URL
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
    )
    .expect("the config is written");
    let cli = <Cli as clap::Parser>::try_parse_from([
        std::ffi::OsString::from("ostrel"),
        "--config".into(),
        path.into_os_string(),
        "migrate".into(),
    ])
    .expect("migrate parses");
    let url = format!("postgres://ostrel:secret@{address}/ostrel");
    let (mut out, mut err, mut input) = (Vec::new(), Vec::new(), &b""[..]);
    let at_url = |name: &str| (name == "OSTREL_POSTGRES_URL").then(|| url.clone().into());
    let mut io = io_over(
        &mut out,
        &mut err,
        &mut input,
        ostrel_config::SecretSource {
            env_var: &at_url,
            read_file: &|_| Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
        },
    );
    let started = tokio::time::Instant::now();

    let refused = migrated(&cli, &mut io).await;

    let error = refused.expect_err("nothing listens there");
    assert!(
        error
            .to_string()
            .starts_with("the backend cannot be reached: cannot connect to Postgres: "),
        "{error}"
    );
    let waited = started.elapsed();
    assert!(
        waited >= std::time::Duration::from_secs(2 + 4 + 8 + 16),
        "{waited:?}"
    );
    assert!(
        waited < std::time::Duration::from_secs(2 + 4 + 8 + 16 + 32),
        "{waited:?}"
    );
}
