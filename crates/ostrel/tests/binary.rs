//! The binary as a process: what it prints, what it exits with, and that it drains on `SIGTERM`.

use std::error::Error;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

type Ok = Result<(), Box<dyn Error>>;

/// The binary cargo built for this test.
const OSTREL: &str = env!("CARGO_BIN_EXE_ostrel");

const P256_D: &str = "vl_hWlSc_IQjocmMpRu2DpJPG07SjqFxpVwyKxMoWnc";
const P256_X: &str = "ZB0md2npgeeb7K35D6Oy_KQGIJm8n0O-dSN17ECY1g4";
const P256_Y: &str = "mDLYHogWVoDB_F8kP7DS6-JQULUDP_NCVWruFsZKxdw";

#[path = "common/ports.rs"]
mod ports;

fn config_file(name: &str, yaml: &str) -> Result<PathBuf, Box<dyn Error>> {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("{name}-{}.yaml", uuid::Uuid::now_v7()));
    std::fs::write(&path, yaml)?;
    Ok(path)
}

#[test]
fn version_prints_one_json_line_and_exits_zero() -> Ok {
    let ran = Command::new(OSTREL).arg("version").output()?;

    assert!(ran.status.success(), "{ran:?}");
    let printed = String::from_utf8(ran.stdout)?;
    assert_eq!(printed.lines().count(), 1, "{printed} is one line");
    let report: serde_json::Value = serde_json::from_str(printed.trim_end())?;
    assert_eq!(report["gateway_protocols"][0], "ostrel.gateway.v1");
    assert_eq!(
        report["features"]["profiling"],
        serde_json::Value::Bool(cfg!(feature = "profiling"))
    );
    assert!(report["features"]["test_clock"].is_boolean(), "{report}");
    assert_eq!(String::from_utf8(ran.stderr)?, "");
    Ok(())
}

#[test]
fn a_command_line_the_binary_does_not_understand_exits_two() -> Ok {
    let ran = Command::new(OSTREL).arg("frobnicate").output()?;

    assert_eq!(ran.status.code(), Some(2));
    Ok(())
}

#[test]
fn asking_for_help_exits_zero() -> Ok {
    let ran = Command::new(OSTREL).arg("--help").output()?;

    assert_eq!(ran.status.code(), Some(0));
    Ok(())
}

#[test]
fn a_subcommand_that_refuses_exits_one_and_says_why_on_stderr() -> Ok {
    let ran = Command::new(OSTREL)
        .args([
            "--config",
            "/there/is/no/such/config.yaml",
            "config",
            "check",
        ])
        .output()?;

    assert_eq!(ran.status.code(), Some(1));
    assert_eq!(String::from_utf8(ran.stdout)?, "");
    assert_eq!(
        String::from_utf8(ran.stderr)?,
        "cannot read config file `/there/is/no/such/config.yaml`\n"
    );
    Ok(())
}

#[test]
fn secret_hash_reads_the_secret_from_the_process_stdin() -> Ok {
    use std::io::Write as _;

    let mut running = Command::new(OSTREL)
        .args(["secret", "hash"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    running
        .stdin
        .take()
        .ok_or("the child has no stdin")?
        .write_all(b"s3cr3t\n")?;
    let ran = running.wait_with_output()?;

    assert!(ran.status.success());
    assert!(String::from_utf8(ran.stdout)?.starts_with("$argon2id$v=19$"));
    Ok(())
}

/// The signal a node is told to stop with before it is ready, as an orchestrator that stops a pod during its
/// start does, once the node took its lease and bound its first port. Whether the signal then ends the start
/// or drains a node that became ready meanwhile depends on the schedule; what holds on every schedule is that
/// the node exits zero and says once that it gave its lease up, after it said it listens for the signal.
fn terminated_before_ready(subcommand: &str, name: &str, yaml: &str) -> Ok {
    let path = config_file(name, yaml)?;
    let mut node = RunningNode(
        Command::new(OSTREL)
            .args(["--config", &path.display().to_string(), subcommand])
            .env("OSTREL_SIGNING_KEYS", signing_keys())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let logged = logged_lines(node.0.stdout.take().ok_or("the node's stdout was piped")?);

    let listening = logged_within(&logged, "this node listens for SIGTERM and SIGINT");
    let bound = logged_within(&logged, "this node bound a port");
    let signalled = Command::new("kill")
        .args(["-TERM", &node.0.id().to_string()])
        .status()?;
    let exit = exit_within(&mut node.0, Duration::from_secs(60))?;

    assert!(listening, "the node never said it listens for SIGTERM");
    assert!(bound, "the node never bound a port");
    assert!(signalled.success(), "the node was sent SIGTERM");
    assert_eq!(
        exit.map(|status| status.code()),
        Some(Some(0)),
        "a node that was stopped while it started exits zero, and in time"
    );
    let rest = rest_of(&logged);
    assert_eq!(
        saying(&rest, "this node gave its lease up"),
        1,
        "a node that was stopped says once that it gave its lease up, whether the signal ended its start or drained it: {rest:?}"
    );
    Ok(())
}

#[test]
fn a_node_that_is_sent_sigterm_once_it_bound_a_port_exits_zero_having_given_its_lease_up() -> Ok {
    terminated_before_ready("serve", "binary-serve-early", &serve_yaml())
}

#[test]
fn a_dev_node_that_is_sent_sigterm_once_it_bound_a_port_exits_zero_having_given_its_lease_up() -> Ok
{
    terminated_before_ready("dev", "binary-dev-early", &dev_yaml())
}

/// What a node writes on its standard output, one JSON line at a time, as it writes it.
fn logged_lines(stdout: std::process::ChildStdout) -> std::sync::mpsc::Receiver<serde_json::Value> {
    use std::io::BufRead as _;

    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(stdout)
            .lines()
            .map_while(Result::ok)
        {
            if let Ok(parsed) = serde_json::from_str(&line)
                && sender.send(parsed).is_err()
            {
                return;
            }
        }
    });
    receiver
}

/// Every line the node logs from now until its output ends, which is when it exits.
fn rest_of(logged: &std::sync::mpsc::Receiver<serde_json::Value>) -> Vec<serde_json::Value> {
    let mut rest = Vec::new();
    while let Ok(line) = logged.recv_timeout(Duration::from_secs(60)) {
        rest.push(line);
    }
    rest
}

/// How many of `lines` say `msg`.
fn saying(lines: &[serde_json::Value], msg: &str) -> usize {
    lines.iter().filter(|line| ports::says(line, msg)).count()
}

/// Whether the node logs a line saying `msg` within a minute, reading what it logged as it goes.
fn logged_within(logged: &std::sync::mpsc::Receiver<serde_json::Value>, msg: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(60);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match logged.recv_timeout(left) {
            Ok(line) if ports::says(&line, msg) => return true,
            Ok(_other) => {}
            Err(_ended_or_timed_out) => return false,
        }
    }
    false
}

fn signing_keys() -> String {
    format!(
        r#"{{"keys":[{{"kid":"sk-1","status":"active","jwk":{{"kty":"EC","crv":"P-256","x":"{P256_X}","y":"{P256_Y}","d":"{P256_D}"}}}}]}}"#
    )
}

fn serve_yaml() -> String {
    "\
cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:0
control:
  bind: 127.0.0.1:0
ops:
  bind: 127.0.0.1:0
auth:
  client:
    issuer: https://ostrel.internal.acme.com
    signing_keys_env: OSTREL_SIGNING_KEYS
"
    .to_owned()
}

fn dev_yaml() -> String {
    "\
cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:0
control:
  bind: 127.0.0.1:0
ops:
  bind: 127.0.0.1:0
"
    .to_owned()
}

#[test]
fn a_node_drains_on_sigterm_and_exits_zero() -> Ok {
    let path = config_file("binary-serve", &serve_yaml())?;
    let mut node = RunningNode(
        Command::new(OSTREL)
            .args(["--config", &path.display().to_string(), "serve"])
            .env("OSTREL_SIGNING_KEYS", signing_keys())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let logged = logged_lines(node.0.stdout.take().ok_or("the node's stdout was piped")?);
    let ops = ops_port_when_ready(&logged);
    let ready = ops.is_some_and(|ops| ready_within(ops, Duration::from_secs(20)));
    let signalled = Command::new("kill")
        .args(["-TERM", &node.0.id().to_string()])
        .status()?;
    let exit = exit_within(&mut node.0, Duration::from_secs(60))?;

    assert!(ready, "the node never became ready");
    assert!(signalled.success(), "the node was sent SIGTERM");
    assert_eq!(
        exit.map(|status| status.code()),
        Some(Some(0)),
        "a node that drained exits zero, and in time"
    );
    let rest = rest_of(&logged);
    assert_eq!(
        saying(&rest, "this node drained"),
        1,
        "the node was ready, so the signal drained it: {rest:?}"
    );
    assert_eq!(saying(&rest, "this node was stopped while it started"), 0);
    Ok(())
}

#[test]
fn a_dev_node_prints_its_banner_first_and_drains_on_sigterm_and_exits_zero() -> Ok {
    let path = config_file("binary-dev", &dev_yaml())?;
    let mut node = RunningNode(
        Command::new(OSTREL)
            .args(["--config", &path.display().to_string(), "dev"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?,
    );
    let logged = logged_lines(node.0.stdout.take().ok_or("the node's stdout was piped")?);
    let ops = ops_port_when_ready(&logged);
    let ready = ops.is_some_and(|ops| ready_within(ops, Duration::from_secs(20)));
    let signalled = Command::new("kill")
        .args(["-TERM", &node.0.id().to_string()])
        .status()?;
    let exit = exit_within(&mut node.0, Duration::from_secs(60))?;

    assert!(ready, "the node never became ready");
    assert!(signalled.success(), "the node was sent SIGTERM");
    assert_eq!(
        exit.map(|status| status.code()),
        Some(Some(0)),
        "a node that drained exits zero, and in time"
    );
    let rest = rest_of(&logged);
    assert_eq!(
        saying(&rest, "this node drained"),
        1,
        "the node was ready, so the signal drained it: {rest:?}"
    );
    let mut stderr = String::new();
    node.0
        .stderr
        .take()
        .ok_or("the node's stderr was piped")?
        .read_to_string(&mut stderr)?;
    let banner = ostrel::dev::banner::text(&ostrel::dev::settings::DevSettings::from_file(&path)?);
    assert!(
        stderr.starts_with(&banner),
        "the banner is the first thing the node says: {stderr}"
    );
    Ok(())
}

/// What a dev node started with `flags` wrote on stderr before it drained on `SIGTERM`.
fn banner_of_dev_node_started_with(name: &str, flags: &[&str]) -> Result<String, Box<dyn Error>> {
    let path = config_file(name, &dev_yaml())?;
    let mut node = RunningNode(
        Command::new(OSTREL)
            .args(["--config", &path.display().to_string(), "dev"])
            .args(flags)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?,
    );
    let logged = logged_lines(node.0.stdout.take().ok_or("the node's stdout was piped")?);
    let ready = ops_port_when_ready(&logged).is_some();
    let signalled = Command::new("kill")
        .args(["-TERM", &node.0.id().to_string()])
        .status()?;
    let exit = exit_within(&mut node.0, Duration::from_secs(60))?;
    assert!(ready, "the node never became ready");
    assert!(signalled.success(), "the node was sent SIGTERM");
    assert_eq!(exit.map(|status| status.code()), Some(Some(0)));
    let mut stderr = String::new();
    node.0
        .stderr
        .take()
        .ok_or("the node's stderr was piped")?
        .read_to_string(&mut stderr)?;
    Ok(stderr)
}

#[test]
fn a_dev_node_started_with_the_data_bind_flag_says_on_stderr_that_the_data_port_is_open() -> Ok {
    let stderr =
        banner_of_dev_node_started_with("binary-dev-data-bind", &["--data-bind", "0.0.0.0:0"])?;

    assert!(
        stderr.contains(
            "THE DATA PORT IS OPEN TO THE NETWORK: `--data-bind` put the gRPC Listener `internal` on\n  0.0.0.0:0,"
        ),
        "the banner names the flag, the Listener and the address: {stderr}"
    );
    assert!(
        !stderr.contains("THE CONTROL PORT IS OPEN"),
        "the control port was not asked for: {stderr}"
    );
    Ok(())
}

#[test]
fn a_dev_node_started_with_the_control_bind_flag_says_on_stderr_that_the_control_port_is_open() -> Ok
{
    let stderr = banner_of_dev_node_started_with(
        "binary-dev-control-bind",
        &["--control-bind", "0.0.0.0:0"],
    )?;

    assert!(
        stderr.contains(
            "THE CONTROL PORT IS OPEN TO THE NETWORK: `--control-bind` put it on\n  0.0.0.0:0,"
        ),
        "the banner names the flag and the address: {stderr}"
    );
    assert!(
        !stderr.contains("THE DATA PORT IS OPEN"),
        "the data port was not asked for: {stderr}"
    );
    Ok(())
}

/// The ports a node logged that it bound by the time it said it is ready, which it says within a minute.
struct BoundPorts {
    ops: u16,
    control: Option<u16>,
}

fn bound_when_ready(logged: &std::sync::mpsc::Receiver<serde_json::Value>) -> Option<BoundPorts> {
    let deadline = Instant::now() + Duration::from_secs(60);
    let (mut ops, mut control) = (None, None);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        let line = logged.recv_timeout(left).ok()?;
        ops = ops.or_else(|| ports::port_bound(&line, "ops"));
        control = control.or_else(|| ports::port_bound(&line, "control"));
        if ports::says(&line, "this node is ready") {
            return Some(BoundPorts { ops: ops?, control });
        }
    }
    None
}

fn ops_port_when_ready(logged: &std::sync::mpsc::Receiver<serde_json::Value>) -> Option<u16> {
    bound_when_ready(logged).map(|bound| bound.ops)
}

/// Whether the node's ops port says it is ready within `within`.
fn ready_within(ops: u16, within: Duration) -> bool {
    let started = Instant::now();
    while started.elapsed() < within {
        if reads_ready(ops) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// How long a probe waits for the node to answer once it is connected: a bound after which the read fails, so
/// that a node that accepts and never answers cannot hang the test.
const PROBE_READ_BOUND: Duration = Duration::from_secs(10);

/// Reads `/readyz` over one connection, without an HTTP client.
fn reads_ready(ops: u16) -> bool {
    use std::io::{Read as _, Write as _};

    let Ok(mut probe) = std::net::TcpStream::connect(("127.0.0.1", ops)) else {
        return false;
    };
    if probe
        .write_all(b"GET /readyz HTTP/1.1\r\nHost: ops\r\nConnection: close\r\n\r\n")
        .is_err()
    {
        return false;
    }
    if probe.set_read_timeout(Some(PROBE_READ_BOUND)).is_err() {
        return false;
    }
    let mut answered = String::new();
    probe.read_to_string(&mut answered).is_ok() && answered.starts_with("HTTP/1.1 200")
}

/// A node process that is killed when the test ends, however it ends.
struct RunningNode(std::process::Child);

impl Drop for RunningNode {
    fn drop(&mut self) {
        let _killed = self.0.kill();
        let _reaped = self.0.wait();
    }
}

/// Waits for `child` at most `within`; `None` when it is still running then.
fn exit_within(
    child: &mut std::process::Child,
    within: Duration,
) -> Result<Option<std::process::ExitStatus>, Box<dyn Error>> {
    let started = Instant::now();
    while started.elapsed() < within {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(None)
}

#[test]
fn a_node_keeps_answering_after_a_contract_is_pushed_to_it() -> Ok {
    let yaml = dev_yaml();
    let path = config_file("binary-push", &yaml)?;
    let config = path.display().to_string();
    let contracts = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/contracts");
    let protos = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../proto");

    let mut node = RunningNode(
        Command::new(OSTREL)
            .args(["--config", &config, "dev"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let logged = logged_lines(node.0.stdout.take().ok_or("the node's stdout was piped")?);
    let BoundPorts { ops, control } =
        bound_when_ready(&logged).ok_or("the node never said it is ready")?;
    let control = control.ok_or("the dev node binds a control port")?;
    assert!(
        ready_within(ops, Duration::from_secs(20)),
        "the node never became ready"
    );

    let mut push = Command::new(OSTREL)
        .args(["--config", &config, "contract", "push", "--server"])
        .arg(format!("http://127.0.0.1:{control}"))
        .args(["--package", "acme.orders.v1", "-I"])
        .arg(&contracts)
        .arg("-I")
        .arg(&protos)
        .arg(contracts.join("acme/orders/v1/orders.proto"))
        .env("OSTREL_TOKEN", "dev")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let pushed = exit_within(&mut push, Duration::from_secs(20))?;
    if pushed.is_none() {
        let _killed = push.kill();
        let _reaped = push.wait();
    }

    assert_eq!(
        pushed.and_then(|status| status.code()),
        Some(0),
        "the push did not finish: the node stopped answering its control port"
    );
    assert!(
        ready_within(ops, Duration::from_secs(10)),
        "the node stopped answering its ops port after a contract push"
    );
    Ok(())
}
