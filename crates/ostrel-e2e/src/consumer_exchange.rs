//! The exchange of a consumer harness: what a consumer built from a release is asked to do, what it must answer,
//! and where the node it talks to comes from. The consumer is any executable that takes the commands of
//! `scripts/consumers`: `describe <file>`, `respond` and `call`.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use testcontainers::core::WaitFor;
use testcontainers::runners::AsyncRunner as _;
use testcontainers::{GenericImage, ImageExt as _};

/// The protobuf package of the contract every consumer serves and calls.
pub const PACKAGE: &str = "consumer.words.v1";

const TEXT: &str = "Grüße ✓ 你好";
const NUMBERS: [i32; 3] = [3, -1, 40];
const BLOB: [u8; 5] = [0x00, 0xff, 0x10, 0x80, 0x7f];

fn hex(octets: impl IntoIterator<Item = u8>) -> String {
    octets
        .into_iter()
        .flat_map(|octet| [octet >> 4, octet & 0x0f])
        .filter_map(|digit| char::from_digit(u32::from(digit), 16))
        .collect()
}

/// The flags of the request the caller sends, which only a stub that encodes and a stub that decodes every field
/// right can turn into [`expected_reply`].
pub fn request_arguments() -> Vec<String> {
    let numbers: Vec<String> = NUMBERS.iter().map(ToString::to_string).collect();
    vec![
        "--text".to_owned(),
        TEXT.to_owned(),
        "--numbers".to_owned(),
        numbers.join(","),
        "--blob-hex".to_owned(),
        hex(BLOB),
    ]
}

/// Which SDK is under test and which run built it: the answers the caller can only print if its stub was generated
/// from the contract of this run, and its responder is the SDK that was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Expectation<'a> {
    /// The name the SDK answers by, such as `ostrel-rust`.
    pub sdk: &'a str,
    /// The value of the contract's `Run` enum that the harness wrote for this run.
    pub run: &'a str,
}

/// The line the caller prints for the answer.
pub fn expected_reply(expectation: &Expectation<'_>) -> String {
    format!(
        "reply reversed={} sum={} blob={} by={} run={}",
        TEXT.chars().rev().collect::<String>(),
        NUMBERS.iter().sum::<i32>(),
        hex(BLOB.iter().rev().copied()),
        expectation.sdk,
        expectation.run,
    )
}

/// The line the responder prints when its handler runs.
pub fn handled_line() -> String {
    format!("handled {TEXT}")
}

/// What the two processes of the exchange did.
#[derive(Debug, Clone)]
pub struct Observed {
    pub caller_printed: Vec<String>,
    pub caller_succeeded: bool,
    pub responder_handled: Vec<String>,
}

/// Why an exchange does not count as the call M1 asks for.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error(
        "the consumer made no call: its caller printed no `reply` line and its responder handled nothing"
    )]
    NoCall,
    #[error("the caller failed after printing: {printed}")]
    CallerFailed { printed: String },
    #[error("the reply is not the one the request decides: expected `{expected}`, got `{got}`")]
    WrongReply { expected: String, got: String },
    #[error("the responder handled {count} calls, not exactly one: {handled:?}")]
    HandledCount { count: usize, handled: Vec<String> },
}

/// Whether `observed` is a caller that got the reply its request decides from a responder that handled that
/// request once.
pub fn judge(observed: &Observed, expectation: &Expectation<'_>) -> Result<(), Refusal> {
    let reply = observed
        .caller_printed
        .iter()
        .find(|line| line.starts_with("reply "));
    if reply.is_none() && observed.responder_handled.is_empty() && observed.caller_succeeded {
        return Err(Refusal::NoCall);
    }
    if !observed.caller_succeeded {
        return Err(Refusal::CallerFailed {
            printed: observed.caller_printed.join("\n"),
        });
    }
    let expected = expected_reply(expectation);
    let got = reply.cloned().unwrap_or_default();
    if got != expected {
        return Err(Refusal::WrongReply { expected, got });
    }
    if observed.responder_handled != [handled_line()] {
        return Err(Refusal::HandledCount {
            count: observed.responder_handled.len(),
            handled: observed.responder_handled.clone(),
        });
    }
    Ok(())
}

/// What the harness binary is asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Judge the exchange of a consumer, whose SDK answers by `sdk` and whose contract names `run`.
    Exchange {
        consumer: PathBuf,
        sdk: String,
        run: String,
    },
    /// Put the binary of the released image, which is the stub generator of three languages, into `directory`.
    Generator { directory: PathBuf },
}

/// The words given to the harness binary are neither of its two forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "usage: ostrel-e2e-consumer-exchange <consumer> <sdk> <run> | ostrel-e2e-consumer-exchange generator <directory>"
)]
pub struct Usage;

impl Command {
    /// # Errors
    ///
    /// [`Usage`] where `words` are neither `<consumer> <sdk> <run>` nor `generator <directory>`.
    pub fn parse(words: &[String]) -> Result<Self, Usage> {
        match words {
            [word, directory] if word == "generator" => Ok(Self::Generator {
                directory: PathBuf::from(directory),
            }),
            [word, ..] if word == "generator" => Err(Usage),
            [consumer, sdk, run] => Ok(Self::Exchange {
                consumer: PathBuf::from(consumer),
                sdk: sdk.clone(),
                run: run.clone(),
            }),
            _ => Err(Usage),
        }
    }
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.filter(|text| !text.is_empty())
}

/// Where a node comes from: the binary of the environment's `OSTREL_BIN`, else the image of `OSTREL_IMAGE`, else
/// the released image of the version the packages carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeSource {
    Binary(PathBuf),
    Image(String),
}

impl NodeSource {
    /// An empty value is unset.
    pub fn of(binary: Option<&str>, image: Option<&str>, version: &str) -> Self {
        match (non_empty(binary), non_empty(image)) {
            (Some(path), _) => Self::Binary(path.into()),
            (None, Some(reference)) => Self::Image(reference.to_owned()),
            (None, None) => Self::Image(format!("ghcr.io/naharoo/ostrel:{version}")),
        }
    }
}

/// Where the binary of the released image lies in it.
const BINARY_IN_THE_IMAGE: &str = "/usr/local/bin/ostrel";

/// Why a node binary could not be had from its source.
#[derive(Debug, thiserror::Error)]
pub enum NodeUnavailable {
    #[error("the image `{reference}` could not be used: {source}")]
    Image {
        reference: String,
        source: testcontainers::TestcontainersError,
    },
    #[error(
        "the binary {path} is not the released artefact: a stub generator is taken from an image, never from a binary the repository built"
    )]
    NotReleased { path: PathBuf },
    #[error("the binary copied out of the image, {path}, cannot be made executable: {source}")]
    Unrunnable {
        path: PathBuf,
        source: std::io::Error,
    },
}

/// The name and the tag of an image reference, where the tag follows the last `/`; none is `latest`.
fn name_and_tag(reference: &str) -> (&str, &str) {
    match reference.rsplit_once(':') {
        Some((name, tag)) if !tag.contains('/') => (name, tag),
        _ => (reference, "latest"),
    }
}

/// What the image's entrypoint prints for `--version`: the program and the version of the release.
pub fn version_banner(version: &str) -> String {
    format!("ostrel {version}")
}

impl NodeSource {
    /// The binary that generates stubs where the generator is the node binary: the one an image carries, and never a
    /// binary named by path, which nothing shows the release holds.
    pub async fn released_binary_in(
        &self,
        directory: &Path,
        version: &str,
    ) -> Result<PathBuf, NodeUnavailable> {
        match self {
            Self::Binary(path) => Err(NodeUnavailable::NotReleased { path: path.clone() }),
            Self::Image(_) => self.binary_in(directory, version).await,
        }
    }

    /// The binary the node runs as: the one named, or the one the image holds, copied out of a container whose
    /// entrypoint was run once and printed [`version_banner`] of `version`, into `directory`. What is proved of an
    /// image is that its entrypoint runs as its user and is the release of `version`, and that the binary it carries
    /// is the node; the node itself runs as a process of the harness, on the architecture of the host, as it does in
    /// every end-to-end test, so the image's filesystem, environment and default configuration are never a node's.
    pub async fn binary_in(
        &self,
        directory: &Path,
        version: &str,
    ) -> Result<PathBuf, NodeUnavailable> {
        let reference = match self {
            Self::Binary(path) => return Ok(path.clone()),
            Self::Image(reference) => reference,
        };
        let failed = |source| NodeUnavailable::Image {
            reference: reference.clone(),
            source,
        };
        let (name, tag) = name_and_tag(reference);
        let container = GenericImage::new(name, tag)
            .with_wait_for(WaitFor::message_on_stdout(version_banner(version)))
            .with_cmd(["--version"])
            .start()
            .await
            .map_err(failed)?;
        let target = directory.join("ostrel");
        container
            .copy_file_from(BINARY_IN_THE_IMAGE, target.as_path())
            .await
            .map_err(failed)?;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).map_err(
            |source| NodeUnavailable::Unrunnable {
                path: target.clone(),
                source,
            },
        )?;
        Ok(target)
    }
}

#[cfg(test)]
#[path = "consumer_exchange_test.rs"]
mod consumer_exchange_test;
