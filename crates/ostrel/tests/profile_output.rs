//! The profile of the binary as a process: asked for in the environment, written when the process ends, and a
//! request the binary cannot honour is a refusal and never an ignored variable.

use std::error::Error;
use std::path::PathBuf;
use std::process::Command;
#[cfg(feature = "profiling")]
use std::{
    io::{BufRead as _, BufReader},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

type Ok = Result<(), Box<dyn Error>>;

const OSTREL: &str = env!("CARGO_BIN_EXE_ostrel");
const OUTPUT_VAR: &str = "OSTREL_PROFILE_OUTPUT";

/// How long the real clock lets a node take to be ready, and to exit after `SIGTERM`, before the test is failed:
/// only a node that never gets there waits this long.
#[cfg(feature = "profiling")]
const BOUND: Duration = Duration::from_secs(120);

#[cfg(feature = "profiling")]
const DEV_CONFIG: &str = "\
cluster:
  name: dev
backend:
  kind: memory
listeners:
  - name: dev
    kind: grpc
    bind: 127.0.0.1:0
control:
  bind: 127.0.0.1:0
ops:
  bind: 127.0.0.1:0
";

fn output_path(name: &str) -> PathBuf {
    std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("{name}-{}.folded", uuid::Uuid::now_v7()))
}

#[test]
fn an_empty_variable_is_refused_with_exit_one_and_the_reason_on_stderr() -> Ok {
    let ran = Command::new(OSTREL)
        .arg("version")
        .env(OUTPUT_VAR, "")
        .output()?;

    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    assert_eq!(
        String::from_utf8(ran.stderr)?,
        "OSTREL_PROFILE_OUTPUT is set to the empty string, which names no file\n"
    );
    assert_eq!(String::from_utf8(ran.stdout)?, "");
    Ok(())
}

#[cfg(feature = "profiling")]
#[test]
fn a_profiling_build_writes_the_file_the_variable_names_when_the_command_ends() -> Ok {
    let path = output_path("ends");

    let ran = Command::new(OSTREL)
        .arg("version")
        .env(OUTPUT_VAR, &path)
        .output()?;

    assert_eq!(ran.status.code(), Some(0), "{ran:?}");
    assert!(path.is_file(), "{} was not written", path.display());
    std::fs::remove_file(&path)?;
    Ok(())
}

/// A node process that is killed when the test ends, however it ends, unless its exit was seen.
#[cfg(feature = "profiling")]
struct RunningNode {
    pid: u32,
    exited: Arc<AtomicBool>,
}

#[cfg(feature = "profiling")]
impl Drop for RunningNode {
    fn drop(&mut self) {
        if !self.exited.load(Ordering::SeqCst) {
            drop(
                Command::new("kill")
                    .arg("-KILL")
                    .arg(self.pid.to_string())
                    .status(),
            );
        }
    }
}

#[cfg(feature = "profiling")]
#[test]
fn a_dev_node_stopped_with_sigterm_exits_zero_and_leaves_its_profile_as_folded_stacks() -> Ok {
    let directory = output_path("sigterm");
    std::fs::create_dir_all(&directory)?;
    let config = directory.join("dev.yaml");
    std::fs::write(&config, DEV_CONFIG)?;
    let profile = directory.join("node.folded");
    let mut child = Command::new(OSTREL)
        .arg("--config")
        .arg(&config)
        .arg("dev")
        .env(OUTPUT_VAR, &profile)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let exited = Arc::new(AtomicBool::new(false));
    let node = RunningNode {
        pid: child.id(),
        exited: Arc::clone(&exited),
    };
    let stdout = child
        .stdout
        .take()
        .ok_or("the node has no standard output")?;
    let (logged, lines) = mpsc::channel();
    let _reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if logged.send(line).is_err() {
                return;
            }
        }
    });
    let (ended, exit) = mpsc::channel();
    let _waiter = std::thread::spawn(move || {
        let waited = child.wait();
        exited.store(true, Ordering::SeqCst);
        drop(ended.send(waited));
    });
    let mut printed = Vec::new();
    loop {
        match lines.recv_timeout(BOUND) {
            Ok(line) if line.contains("this node is ready") => break,
            Ok(line) => printed.push(line),
            Err(stalled) => {
                return Err(format!("the node was not ready ({stalled}): {printed:#?}").into());
            }
        }
    }

    let sent = Command::new("kill")
        .arg("-TERM")
        .arg(node.pid.to_string())
        .status()?;
    assert!(sent.success(), "kill -TERM {} failed", node.pid);
    let status = exit
        .recv_timeout(BOUND)
        .map_err(|stalled| format!("the node did not exit after SIGTERM ({stalled})"))??;

    assert_eq!(status.code(), Some(0), "{status:?}");
    let text = std::fs::read_to_string(&profile)?;
    for line in text.lines() {
        let (stack, samples) = line
            .rsplit_once(' ')
            .ok_or_else(|| format!("{line:?} is not `stack samples`"))?;
        assert!(!stack.is_empty(), "{line:?} has no stack");
        samples.parse::<u64>()?;
    }
    std::fs::remove_dir_all(&directory)?;
    Ok(())
}

#[cfg(feature = "profiling")]
#[test]
fn a_profile_that_cannot_be_written_fails_the_process_and_says_where() -> Ok {
    let path = output_path("unwritable")
        .join("missing")
        .join("node.folded");

    let ran = Command::new(OSTREL)
        .arg("version")
        .env(OUTPUT_VAR, &path)
        .output()?;

    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    let said = String::from_utf8(ran.stderr)?;
    assert!(
        said.starts_with(&format!(
            "the profile cannot be written to {}: ",
            path.display()
        )),
        "{said}"
    );
    Ok(())
}

#[cfg(not(feature = "profiling"))]
#[test]
fn a_build_without_profiling_refuses_a_variable_naming_a_file_and_writes_none() -> Ok {
    let path = output_path("refused");

    let ran = Command::new(OSTREL)
        .arg("version")
        .env(OUTPUT_VAR, &path)
        .output()?;

    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    assert_eq!(
        String::from_utf8(ran.stderr)?,
        format!(
            "OSTREL_PROFILE_OUTPUT is set to {path:?} but this binary was built without the `profiling` feature, so it would write no profile: unset it or build with `--features profiling`\n"
        )
    );
    assert!(!path.exists());
    Ok(())
}
