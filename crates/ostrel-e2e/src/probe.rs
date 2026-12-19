//! The probe of a node of a manual-clock cluster: what a scenario asks it, and how it answers.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::armed_loops::{Answer, Unreadable, decode_answer, encode_answer};

/// Why an ask or a nudge failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProbeError {
    #[error("the probe cannot be reached: {0}")]
    Io(String),
    #[error("the probe refused the line `{0}`")]
    Refused(String),
    #[error("the probe answered what is no answer: {0}")]
    Unreadable(#[from] Unreadable),
    #[error("the probe answered `{0}` to a release, and only `done` says that the node was told")]
    NotDone(String),
}

/// How long an ask waits for the answer of a node: no longer than the wait of a scenario that asks.
const ANSWER_BOUND: Duration = crate::wait::GRACE;

const LOOPS: &str = "loops";
const ADVANCE: &str = "advance";
const RELEASE: &str = "release";
const REFUSED: &str = "refused ";

/// A probe that serves until it is dropped.
#[derive(Debug)]
pub struct Served {
    port: u16,
    stopped: Arc<AtomicBool>,
}

impl Served {
    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        drop(TcpStream::connect(("127.0.0.1", self.port)));
    }
}

/// Serves `listener` for the launch `token`: the line `loops <token>` is answered by what `source` returns when it
/// is called after the line was read, so that a probe that took the port of a dead launch refuses the ask meant
/// for that launch, the line `advance` runs `advance` and is answered `done`, any other line is refused. One thread blocks in
/// `accept` and one thread serves each connection, so that an `advance` that waits holds no ask back.
pub fn serve(
    listener: &TcpListener,
    token: &str,
    source: Arc<dyn Fn() -> Answer + Send + Sync>,
    advance: Arc<dyn Fn() + Send + Sync>,
) -> std::io::Result<Served> {
    serve_releasing(listener, token, source, advance, Arc::new(|| {}))
}

/// As [`serve`], and the line `release` runs `release` and is answered `done`.
pub fn serve_releasing(
    listener: &TcpListener,
    token: &str,
    source: Arc<dyn Fn() -> Answer + Send + Sync>,
    advance: Arc<dyn Fn() + Send + Sync>,
    release: Arc<dyn Fn() + Send + Sync>,
) -> std::io::Result<Served> {
    let listener = listener.try_clone()?;
    let asked = format!("{LOOPS} {token}");
    let port = listener.local_addr()?.port();
    let stopped = Arc::new(AtomicBool::new(false));
    let stopping = Arc::clone(&stopped);
    std::thread::Builder::new()
        .name("probe-accept".to_owned())
        .spawn(move || {
            for stream in listener.incoming() {
                if stopping.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else {
                    continue;
                };
                let (source, advance, release) = (
                    Arc::clone(&source),
                    Arc::clone(&advance),
                    Arc::clone(&release),
                );
                let asked = asked.clone();
                std::thread::spawn(move || {
                    serve_connection(stream, &asked, &*source, &*advance, &*release);
                });
            }
        })?;
    Ok(Served { port, stopped })
}

fn serve_connection(
    mut stream: TcpStream,
    asked: &str,
    source: &(dyn Fn() -> Answer + Send + Sync),
    advance: &(dyn Fn() + Send + Sync),
    release: &(dyn Fn() + Send + Sync),
) {
    let mut line = String::new();
    if BufReader::new(&stream).read_line(&mut line).is_err() {
        return;
    }
    let line = line.trim_end();
    let reply = match line {
        line if line == asked => encode_answer(&source()),
        ADVANCE => {
            advance();
            "done\n".to_owned()
        }
        RELEASE => {
            release();
            "done\n".to_owned()
        }
        other => format!("{REFUSED}{other}\n"),
    };
    drop(stream.write_all(reply.as_bytes()));
}

/// Asks the probe at `port` for the loops and the tallies of its node.
pub fn ask(port: u16, token: &str) -> Result<Answer, ProbeError> {
    let mut stream = connect(port)?;
    stream
        .set_read_timeout(Some(ANSWER_BOUND))
        .and_then(|()| stream.write_all(format!("{LOOPS} {token}\n").as_bytes()))
        .map_err(|error| io_error(&error))?;
    let mut text = String::new();
    stream
        .read_to_string(&mut text)
        .map_err(|error| io_error(&error))?;
    if let Some(line) = text.strip_prefix(REFUSED) {
        return Err(ProbeError::Refused(line.trim_end().to_owned()));
    }
    Ok(decode_answer(&text)?)
}

/// Tells the probe at `port` that the pauses of its node ended, and answers once the node has been told.
pub fn tell_pauses_ended(port: u16) -> Result<(), ProbeError> {
    let mut stream = connect(port)?;
    stream
        .set_read_timeout(Some(ANSWER_BOUND))
        .and_then(|()| stream.write_all(format!("{RELEASE}\n").as_bytes()))
        .map_err(|error| io_error(&error))?;
    let mut text = String::new();
    stream
        .read_to_string(&mut text)
        .map_err(|error| io_error(&error))?;
    if let Some(line) = text.strip_prefix(REFUSED) {
        return Err(ProbeError::Refused(line.trim_end().to_owned()));
    }
    if text == "done\n" {
        Ok(())
    } else {
        Err(ProbeError::NotDone(text))
    }
}

/// Tells the probe at `port` that the offset file changed, without waiting for it to have followed.
pub fn nudge(port: u16) -> Result<(), ProbeError> {
    nudge_within(port, crate::wait::GRACE)
}

/// [`nudge`] that gives up on a probe that does not take the connection within `bound`.
pub fn nudge_within(port: u16, bound: Duration) -> Result<(), ProbeError> {
    TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), bound)
        .map_err(|error| io_error(&error))?
        .write_all(format!("{ADVANCE}\n").as_bytes())
        .map_err(|error| io_error(&error))
}

fn connect(port: u16) -> Result<TcpStream, ProbeError> {
    TcpStream::connect(("127.0.0.1", port)).map_err(|error| io_error(&error))
}

fn io_error(error: &std::io::Error) -> ProbeError {
    ProbeError::Io(error.to_string())
}

#[cfg(test)]
#[path = "probe_test.rs"]
mod probe_test;
