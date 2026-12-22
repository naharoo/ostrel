//! The check that no tracked file identifies an AWS account: an account number beside a marker, an ARN with an
//! account field, an access key id, a variables, state or provider lock file, or a `.gitignore` that no longer
//! keeps those files out.
//!
//! What is scanned is a map of repository-relative path to text, so the check never touches the repository; where it
//! comes from is [`collect`].

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Account numbers that name no account: the all-zero id the fake KMS uses and the id AWS's own documentation uses.
const PLACEHOLDER_ACCOUNTS: [&str; 2] = ["000000000000", "123456789012"];

/// The suffix of the access key id AWS's own documentation uses.
const PLACEHOLDER_KEY_SUFFIX: &[u8] = b"EXAMPLE";

/// Text, lowercase, that marks a 12-digit number near it as an account number.
const ACCOUNT_MARKERS: [&str; 3] = ["arn:", "account", "amazonaws.com"];

/// How many bytes may lie between a marker and the number for the two to be beside each other.
const MARKER_REACH: usize = 40;

const ACCOUNT_NUMBER_DIGITS: usize = 12;
const ACCESS_KEY_PREFIXES: [&[u8]; 2] = [b"AKIA", b"ASIA"];
const ACCESS_KEY_LENGTH: usize = 20;

/// What `.gitignore` must keep out of the repository, each as a whole line.
const REQUIRED_IGNORES: [&str; 11] = [
    "*.tfvars",
    "*.auto.tfvars",
    "backend.hcl",
    ".terraform/",
    "*.tfstate",
    "*.tfstate.*",
    ".terraform.lock.hcl",
    "crash.log",
    "deploy/bench/aws/ssh_config",
    "deploy/bench/aws/.envrc",
    "/bench-results/",
];
const GITIGNORE: &str = ".gitignore";

/// Directories the repository ignores at its root, then at any depth.
const IGNORED_AT_ROOT: [&str; 6] = [
    "target",
    "dist",
    "coverage",
    "capture",
    ".brief",
    "bench-results",
];
const IGNORED_ANYWHERE: [&str; 7] = [
    ".git",
    "node_modules",
    "build",
    ".gradle",
    ".venv",
    "__pycache__",
    ".terraform",
];

/// Files the repository ignores at any depth, apart from the forbidden kinds, which it ignores too.
const IGNORED_FILES: [&str; 3] = ["lcov.info", ".DS_Store", "crash.log"];

/// Where the scanned file list came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Source {
    Git,
    Tree { why: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ForbiddenFile {
    Tfvars,
    Tfstate,
    ProviderLock,
    Plan,
}

impl ForbiddenFile {
    fn of(name: &str) -> Option<Self> {
        if name.ends_with(".tfvars") {
            Some(Self::Tfvars)
        } else if name.ends_with(".tfstate") || name.contains(".tfstate.") {
            Some(Self::Tfstate)
        } else if name == ".terraform.lock.hcl" {
            Some(Self::ProviderLock)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Finding {
    AccountNumber { line: usize },
    Arn { line: usize },
    AccessKeyId { line: usize },
    ForbiddenFile(ForbiddenFile),
    IgnoreEntryMissing(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Violation {
    pub(crate) file: PathBuf,
    pub(crate) finding: Finding,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let file = self.file.display();
        match &self.finding {
            Finding::AccountNumber { line } => write!(
                f,
                "{file}:{line}: a 12-digit number beside an AWS account marker"
            ),
            Finding::Arn { line } => write!(f, "{file}:{line}: an ARN with an account id"),
            Finding::AccessKeyId { line } => write!(f, "{file}:{line}: an access key id"),
            Finding::ForbiddenFile(ForbiddenFile::Tfvars) => {
                write!(
                    f,
                    "{file}: a variables file is never tracked, only its .example"
                )
            }
            Finding::ForbiddenFile(ForbiddenFile::Tfstate) => {
                write!(f, "{file}: an OpenTofu state file is never tracked")
            }
            Finding::ForbiddenFile(ForbiddenFile::ProviderLock) => write!(
                f,
                "{file}: an OpenTofu provider lock file is kept on each machine and never tracked"
            ),
            Finding::ForbiddenFile(ForbiddenFile::Plan) => write!(
                f,
                "{file}: an OpenTofu saved plan holds the whole state and is never tracked"
            ),
            Finding::IgnoreEntryMissing(entry) => write!(f, "{file}: lacks the entry `{entry}`"),
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Report {
    pub(crate) files: usize,
    pub(crate) source: Option<Source>,
    pub(crate) violations: Vec<Violation>,
}

impl Report {
    pub(crate) fn is_ok(&self) -> bool {
        self.violations.is_empty()
    }
}

fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("{count} {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for violation in &self.violations {
            writeln!(f, "{violation}")?;
        }
        let files = plural(self.files, "file");
        if self.is_ok() {
            write!(f, "{files} scanned")?;
            match &self.source {
                None => {}
                Some(Source::Git) => f.write_str(", as listed by git")?,
                Some(Source::Tree { why }) => write!(
                    f,
                    ", as found in the tree because git cannot be asked ({why}), which leaves out what the \
                     repository ignores"
                )?,
            }
            f.write_str(": none identifies an AWS account")
        } else {
            write!(
                f,
                "{} in {files} scanned",
                plural(self.violations.len(), "violation")
            )
        }
    }
}

/// The files to scan: each repository-relative path with its text, non-UTF-8 bytes replaced.
#[derive(Debug)]
pub(crate) struct Scanned {
    pub(crate) files: BTreeMap<PathBuf, String>,
    pub(crate) source: Source,
}

pub(crate) fn check(files: &BTreeMap<PathBuf, String>) -> Report {
    let mut violations = Vec::new();
    for (path, text) in files {
        let name = path.file_name().map(|name| name.to_string_lossy());
        if let Some(kind) = name.as_deref().and_then(ForbiddenFile::of) {
            violations.push(Violation {
                file: path.clone(),
                finding: Finding::ForbiddenFile(kind),
            });
            continue;
        }
        violations.extend(scan_text(text).into_iter().map(|finding| Violation {
            file: path.clone(),
            finding,
        }));
    }
    violations.extend(missing_ignores(files.get(Path::new(GITIGNORE))));
    violations.sort_by(|a, b| a.file.cmp(&b.file));
    Report {
        files: files.len(),
        source: None,
        violations,
    }
}

fn missing_ignores(gitignore: Option<&String>) -> impl Iterator<Item = Violation> {
    let lines: Vec<&str> =
        gitignore.map_or_else(Vec::new, |text| text.lines().map(str::trim).collect());
    REQUIRED_IGNORES
        .into_iter()
        .filter(move |entry| !lines.contains(entry))
        .map(|entry| Violation {
            file: PathBuf::from(GITIGNORE),
            finding: Finding::IgnoreEntryMissing(entry.to_owned()),
        })
}

fn scan_text(text: &str) -> Vec<Finding> {
    let mut found = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line_number = index + 1;
        let line = line.as_bytes();
        let arns = arn_account_fields(line);
        if !arns.is_empty() {
            found.push(Finding::Arn { line: line_number });
        }
        if has_account_number_beside_marker(line, &arns) {
            found.push(Finding::AccountNumber { line: line_number });
        }
        if has_access_key_id(line) {
            found.push(Finding::AccessKeyId { line: line_number });
        }
    }
    found
}

fn is_placeholder_account(number: &[u8]) -> bool {
    PLACEHOLDER_ACCOUNTS
        .iter()
        .any(|placeholder| placeholder.as_bytes() == number)
}

fn occurrences<'a>(line: &'a [u8], needle: &'a [u8]) -> impl Iterator<Item = usize> + 'a {
    line.windows(needle.len())
        .enumerate()
        .filter(move |(_, window)| *window == needle)
        .map(|(at, _)| at)
}

fn ends_arn(byte: u8) -> bool {
    byte.is_ascii_whitespace()
        || matches!(
            byte,
            b'"' | b'\'' | b'`' | b',' | b')' | b'<' | b'>' | b';' | b'\\'
        )
}

/// The byte spans of the account fields of the `arn:aws…` ARNs of `line` that hold a 12-digit number which is not a
/// placeholder.
fn arn_account_fields(line: &[u8]) -> Vec<(usize, usize)> {
    occurrences(line, b"arn:aws")
        .filter_map(|start| {
            let rest = line.get(start..)?;
            let token = rest.get(
                ..rest
                    .iter()
                    .position(|byte| ends_arn(*byte))
                    .unwrap_or(rest.len()),
            )?;
            let mut fields = token.split(|byte| *byte == b':');
            let leading: usize = fields.by_ref().take(4).map(|field| field.len() + 1).sum();
            let account = fields.next()?;
            let is_account = account.len() == ACCOUNT_NUMBER_DIGITS
                && account.iter().all(u8::is_ascii_digit)
                && !is_placeholder_account(account);
            is_account.then_some((start + leading, start + leading + account.len()))
        })
        .collect()
}

/// The maximal runs of exactly twelve digits that no letter touches: their byte spans and their digits.
fn twelve_digit_runs(line: &[u8]) -> Vec<(usize, usize, &[u8])> {
    let chunks: Vec<&[u8]> = line
        .chunk_by(|a, b| a.is_ascii_digit() == b.is_ascii_digit())
        .collect();
    let mut runs = Vec::new();
    let mut offset = 0;
    for (index, chunk) in chunks.iter().enumerate() {
        let start = offset;
        offset += chunk.len();
        let is_number =
            chunk.len() == ACCOUNT_NUMBER_DIGITS && chunk.iter().all(u8::is_ascii_digit);
        let before = index
            .checked_sub(1)
            .and_then(|at| chunks.get(at))
            .and_then(|c| c.last());
        let after = chunks.get(index + 1).and_then(|c| c.first());
        let touches_letter = before.is_some_and(u8::is_ascii_alphabetic)
            || after.is_some_and(u8::is_ascii_alphabetic);
        if is_number && !touches_letter {
            runs.push((start, offset, *chunk));
        }
    }
    runs
}

fn has_account_number_beside_marker(line: &[u8], claimed_by_an_arn: &[(usize, usize)]) -> bool {
    let lowered = line.to_ascii_lowercase();
    let markers: Vec<(usize, usize)> = ACCOUNT_MARKERS
        .iter()
        .flat_map(|marker| {
            occurrences(&lowered, marker.as_bytes()).map(|at| (at, at + marker.len()))
        })
        .collect();
    twelve_digit_runs(line)
        .into_iter()
        .any(|(start, end, number)| {
            !claimed_by_an_arn.contains(&(start, end))
                && !is_placeholder_account(number)
                && markers.iter().any(|(marker_start, marker_end)| {
                    let gap = if end <= *marker_start {
                        marker_start - end
                    } else {
                        start.saturating_sub(*marker_end)
                    };
                    gap <= MARKER_REACH
                })
        })
}

fn has_access_key_id(line: &[u8]) -> bool {
    ACCESS_KEY_PREFIXES.iter().any(|prefix| {
        occurrences(line, prefix).any(|start| {
            let end = start + ACCESS_KEY_LENGTH;
            let before = start.checked_sub(1).and_then(|at| line.get(at));
            let after = line.get(end);
            line.get(start..end).is_some_and(|key| {
                key.iter()
                    .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
                    && !key.ends_with(PLACEHOLDER_KEY_SUFFIX)
                    && !before.is_some_and(u8::is_ascii_alphanumeric)
                    && !after.is_some_and(u8::is_ascii_alphanumeric)
            })
        })
    })
}

/// The files to scan. Git is asked first, through `ls_files`, and what it lists is the repository. Where git cannot
/// be asked (the dev container sees a worktree whose git directory is outside its mount) the tree is walked, leaving
/// out the directories and files the repository ignores by name; with `require_git` that fallback is an error, so a
/// CI run can never be quietly weaker than the listing it was meant to scan.
pub(crate) fn collect(
    root: &Path,
    ls_files: impl FnOnce(&Path) -> io::Result<Vec<u8>>,
    require_git: bool,
) -> io::Result<Scanned> {
    match ls_files(root) {
        Ok(listing) => Ok(Scanned {
            files: read_listed(root, &listing)?,
            source: Source::Git,
        }),
        Err(error) if require_git => Err(io::Error::other(format!(
            "git is required here (CI) and cannot be asked: {error}"
        ))),
        Err(error) => {
            let mut files = BTreeMap::new();
            walk(root, Path::new(""), &mut files)?;
            Ok(Scanned {
                files,
                source: Source::Tree {
                    why: error.to_string(),
                },
            })
        }
    }
}

/// The text of `path` when it is a regular file; a link, a directory or a file that is gone has none.
fn read_regular(path: &Path) -> io::Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => {
            Ok(Some(String::from_utf8_lossy(&fs::read(path)?).into_owned()))
        }
        Ok(_) => Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn read_listed(root: &Path, listing: &[u8]) -> io::Result<BTreeMap<PathBuf, String>> {
    let mut files = BTreeMap::new();
    for path in listing
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
    {
        let path = PathBuf::from(String::from_utf8_lossy(path).into_owned());
        if let Some(text) = read_regular(&root.join(&path))? {
            files.insert(path, text);
        }
    }
    Ok(files)
}

fn walk(root: &Path, relative: &Path, files: &mut BTreeMap<PathBuf, String>) -> io::Result<()> {
    for entry in fs::read_dir(root.join(relative))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = relative.join(&name);
        let kind = entry.file_type()?;
        if kind.is_dir() {
            let ignored = IGNORED_ANYWHERE.contains(&name.as_str())
                || (relative.as_os_str().is_empty() && IGNORED_AT_ROOT.contains(&name.as_str()));
            if !ignored {
                walk(root, &path, files)?;
            }
        } else if kind.is_file()
            && !IGNORED_FILES.contains(&name.as_str())
            && ForbiddenFile::of(&name).is_none()
            && let Some(text) = read_regular(&root.join(&path))?
        {
            files.insert(path, text);
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "account_guard_test.rs"]
mod account_guard_test;
