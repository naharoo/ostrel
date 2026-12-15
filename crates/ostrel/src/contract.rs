//! `ostrel contract check` and `ostrel contract push`: validating a contract against a cluster, or against
//! the config alone.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use ostrel_auth::cel::Attributes;
use ostrel_auth::control::{ControlPrincipal, ControlRole};
use ostrel_backend::SystemClock;
use ostrel_backend_memory::MemoryBackend;
use ostrel_config::SecretSource;
use ostrel_control::admin_api::{CONTRACT_CHECK_PATH, CONTRACT_PUSH_PATH};
use ostrel_registry::latest_revisions::LatestRevisions;
use ostrel_registry::pipeline::{
    ContractPipeline, OwnershipRuleError, PipelineError, PushMode, PushRequest,
};
use prost::Message as _;
use prost_types::FileDescriptorSet;
use serde_json::{Value, json};

use crate::config_check::{self, ConfigProblems, Secrets};
use crate::terminal;
use crate::control_client::{ClientError, ControlClient, Method, server_from};
use crate::token::{SERVER_VAR, TOKEN_VAR};

/// Which of the two contract endpoints a run addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContractEndpoint {
    Check,
    Push,
}

impl ContractEndpoint {
    /// The path the Admin API serves it under.
    fn path(self) -> &'static str {
        match self {
            Self::Check => CONTRACT_CHECK_PATH,
            Self::Push => CONTRACT_PUSH_PATH,
        }
    }
}

/// Why the files a contract subcommand was given are not a contract.
#[derive(Debug, thiserror::Error)]
pub enum ContractInputError {
    #[error("cannot read `{}`", path.display())]
    Unreadable { path: PathBuf },
    #[error("`{}` is not an encoded FileDescriptorSet", path.display())]
    NotADescriptorSet { path: PathBuf },
    #[error("the proto sources do not compile: {0}")]
    Uncompilable(String),
    #[error("a contract is read from `.proto` sources or from descriptor sets, never from both")]
    MixedInput,
    #[error("a contract is read from one descriptor set, not from several")]
    SeveralDescriptorSets,
    #[error("`{}` is a descriptor set without any file", path.display())]
    EmptyDescriptorSet { path: PathBuf },
    #[error("no contract file was given")]
    NoFiles,
}

/// Why a contract subcommand did not answer what the contract is worth.
#[derive(Debug, thiserror::Error)]
pub enum ContractRefused {
    #[error(transparent)]
    Input(#[from] ContractInputError),
    #[error("{0}")]
    Config(#[from] ConfigProblems),
    #[error("{0}")]
    Rejected(#[from] PipelineError),
    #[error("{0}")]
    Reported(Problems),
    #[error(transparent)]
    Client(ClientError),
    #[error("the control plane answered {status}: {}", terminal::safe(body))]
    Unexpected { status: u16, body: String },
    #[error("a contract push needs a bearer token in the `{TOKEN_VAR}` environment variable")]
    NoToken,
    #[error("registry.ownership: {0}")]
    Ownership(#[from] OwnershipRuleError),
    #[error(
        "a contract is checked against a cluster with --server or {SERVER_VAR}, or against the config alone with --offline"
    )]
    NoControl,
}

impl From<ClientError> for ContractRefused {
    fn from(error: ClientError) -> Self {
        match error {
            ClientError::NotJson { status, body } => Self::Unexpected {
                status,
                body: terminal::bounded(&body),
            },
            unreached @ (ClientError::BadServer { .. }
            | ClientError::Insecure { .. }
            | ClientError::Redirected { .. }
            | ClientError::Unreachable { .. }) => {
                Self::Client(unreached)
            }
        }
    }
}

/// What a cluster, or the config alone, made of a contract it accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractAcceptance {
    pub content_hash: String,
    /// The revision a push wrote; a check writes none.
    pub revision: Option<u64>,
    pub diff_summary: String,
    pub warnings: Vec<String>,
}

impl ContractAcceptance {
    /// What the command line prints of it.
    pub fn into_answer(self) -> ContractAnswer {
        let Self {
            content_hash,
            revision,
            diff_summary,
            warnings,
        } = self;
        let line = match revision {
            Some(revision) => format!("revision {revision} ({content_hash}): {diff_summary}"),
            None => format!("{content_hash}: {diff_summary}"),
        };
        ContractAnswer { line, warnings }
    }
}

/// What a subcommand prints: the line a machine reads, and the warnings a person should see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractAnswer {
    pub line: String,
    pub warnings: Vec<String>,
}

/// Every problem a cluster found with a contract, one per line.
#[derive(Debug)]
pub struct Problems(Vec<String>);

impl std::fmt::Display for Problems {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut problems = self.0.iter();
        if let Some(first) = problems.next() {
            write!(f, "{first}")?;
        }
        problems.try_for_each(|problem| write!(f, "\n{problem}"))
    }
}

impl std::error::Error for Problems {}

/// The whole dependency closure of the contract the files hold.
///
/// A file that decodes as a `FileDescriptorSet` is one; anything else is compiled as a `.proto` source,
/// against the `--proto-path` directories, so that a contract can be checked without a `protoc`.
pub fn descriptor_set(
    files: &[PathBuf],
    proto_paths: &[PathBuf],
) -> Result<Bytes, ContractInputError> {
    let mut sets = Vec::new();
    let mut sources = Vec::new();
    for path in files {
        let read = std::fs::read(path)
            .map_err(|_unreadable| ContractInputError::Unreadable { path: path.clone() })?;
        if is_proto_source(path) {
            sources.push(path.clone());
        } else {
            let decoded = FileDescriptorSet::decode(read.as_slice()).map_err(|_undecodable| {
                ContractInputError::NotADescriptorSet { path: path.clone() }
            })?;
            if decoded.file.is_empty() {
                return Err(ContractInputError::EmptyDescriptorSet { path: path.clone() });
            }
            sets.push(read);
        }
    }
    match (sets.len(), sources.is_empty()) {
        (0, false) => compiled(&sources, proto_paths),
        (1, true) => Ok(Bytes::from(sets.swap_remove(0))),
        (0, true) => Err(ContractInputError::NoFiles),
        (_, true) => Err(ContractInputError::SeveralDescriptorSets),
        (_, false) => Err(ContractInputError::MixedInput),
    }
}

fn is_proto_source(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension == "proto")
}

/// Compiles `.proto` sources with their imports resolved against `proto_paths`.
fn compiled(sources: &[PathBuf], proto_paths: &[PathBuf]) -> Result<Bytes, ContractInputError> {
    let uncompilable = |error: protox::Error| ContractInputError::Uncompilable(error.to_string());
    let mut compiler = protox::Compiler::new(proto_paths).map_err(uncompilable)?;
    compiler
        .include_source_info(true)
        .include_imports(true)
        .open_files(sources)
        .map_err(uncompilable)?;
    Ok(Bytes::from(compiler.encode_file_descriptor_set()))
}

/// The body the Admin API reads a contract upload from.
fn upload(package: &str, descriptor_set: &Bytes, mode: PushMode) -> Value {
    json!({
        "package": package,
        "descriptor_set": BASE64.encode(descriptor_set),
        "force": mode == PushMode::Force,
    })
}

/// What a cluster made of the contract, or every problem it found with it.
///
/// Only an `ok` answer with a success status and a content hash is an acceptance; anything else that
/// reports no problem is not understood, whatever it claims.
fn accepted(status: u16, answered: &Value) -> Result<ContractAcceptance, ContractRefused> {
    let ok = answered.get("ok").and_then(Value::as_bool);
    let hash = answered
        .get("content_hash")
        .and_then(Value::as_str)
        .filter(|hash| !hash.is_empty());
    if let (Some(true), true, Some(hash)) = (ok, (200..300).contains(&status), hash) {
        return Ok(ContractAcceptance {
            content_hash: terminal::safe(hash),
            revision: answered.get("revision").and_then(Value::as_u64),
            diff_summary: answered
                .get("diff_summary")
                .and_then(Value::as_str)
                .map(terminal::safe)
                .unwrap_or_default(),
            warnings: warnings_of(answered),
        });
    }
    let problems: Vec<String> = match ok {
        Some(true) => Vec::new(),
        Some(false) | None => answered
            .get("errors")
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |errors| errors.iter().map(problem).collect()),
    };
    if problems.is_empty() {
        return Err(ContractRefused::Unexpected {
            status,
            body: terminal::json_text(answered, false),
        });
    }
    Err(ContractRefused::Reported(Problems(problems)))
}

fn warnings_of(answered: &Value) -> Vec<String> {
    answered
        .get("warnings")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |warnings| {
            warnings
                .iter()
                .map(|warning| format!("warning: {}", problem(warning)))
                .collect()
        })
}

fn problem(reported: &Value) -> String {
    let field = |name: &str| {
        reported
            .get(name)
            .and_then(Value::as_str)
            .map(terminal::safe)
            .unwrap_or_default()
    };
    format!("{}: {}: {}", field("path"), field("code"), field("message"))
}

/// Who an offline check runs as.
///
/// There is no authenticated subject offline and nothing is written, so the check runs as an admin and
/// leaves the ownership rules to the push that reaches the cluster, which is the only one that can apply
/// them to a real principal.
fn offline_principal() -> ControlPrincipal {
    ControlPrincipal {
        subject: "offline".to_owned(),
        control: Attributes::default(),
        role: ControlRole::Admin,
    }
}

/// Checks the contract against the config alone: every step but the breaking-change check, which needs the
/// revisions a cluster holds.
pub async fn offline(
    config: &Path,
    package: &str,
    descriptor_set: &Bytes,
    secrets: &SecretSource<'_>,
) -> Result<ContractAcceptance, ContractRefused> {
    let checked = config_check::checked(config, Secrets::Skip, secrets)?;
    let rules = Arc::new(config_check::contract_rules(
        &checked.config,
        checked.policy,
        checked.cel,
        &checked.tenant,
    ));
    let pipeline = ContractPipeline::new(
        Arc::clone(&rules),
        &checked.config.registry.ownership,
        Arc::new(SystemClock),
    )
    .map_err(ContractRefused::Ownership)?;
    let backend = MemoryBackend::new(Arc::new(SystemClock));
    let latest = LatestRevisions::new(rules);
    let report = pipeline
        .check(
            &backend,
            &latest,
            &offline_principal(),
            &PushRequest {
                package: package.to_owned(),
                descriptor_set: descriptor_set.clone(),
                mode: PushMode::Normal,
            },
        )
        .await?;
    Ok(ContractAcceptance {
        content_hash: report.content_hash.as_str().to_owned(),
        revision: None,
        diff_summary: report.change_summary(),
        warnings: report
            .warning_problems()
            .iter()
            .map(|warning| {
                format!(
                    "warning: {}: {}: {}",
                    warning.path, warning.code, warning.message
                )
            })
            .collect(),
    })
}

/// The cluster a run reaches: the `--server` flag, or else what the environment names.
pub fn control_url(
    flag: Option<&str>,
    env: &dyn Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<String, ContractRefused> {
    server_from(flag, env).ok_or(ContractRefused::NoControl)
}

/// Calls the Admin API of the cluster `client` reaches.
pub async fn through_control(
    client: &ControlClient,
    endpoint: ContractEndpoint,
    package: &str,
    descriptor_set: &Bytes,
    mode: PushMode,
) -> Result<ContractAcceptance, ContractRefused> {
    let answered = client
        .send(
            Method::Post,
            endpoint.path(),
            &[],
            Some(&upload(package, descriptor_set, mode)),
        )
        .await?;
    accepted(answered.status, &answered.body)
}

#[cfg(test)]
#[path = "contract_test.rs"]
mod contract_test;
