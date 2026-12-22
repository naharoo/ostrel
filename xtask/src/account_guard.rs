//! The check that no file the repository holds identifies an AWS account: an account number beside a marker, an ARN
//! with an account field, an access key id, a variables, state, saved plan or provider lock file, or a `.gitignore`
//! that no longer keeps those files out.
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

/// Where an ARN begins, lowercase. It begins a word: `warn:` and `learn:` do not carry it.
const ARN_PREFIX: &[u8] = b"arn:";

/// The ARN fields before the account: the prefix itself, the partition, the service and the region.
const ARN_FIELDS_BEFORE_ACCOUNT: usize = 4;

/// Text, lowercase, that marks a 12-digit number near it as an account number, besides [`ARN_PREFIX`]: the word, the
/// hosts a console address carries, and the attributes and keys that take a bare account id.
const ACCOUNT_MARKERS: [&str; 12] = [
    "account",
    "amazonaws.com",
    "aws.amazon.com",
    "expected_bucket_owner",
    "expectedbucketowner",
    "owner_id",
    "ownerid",
    "registry_id",
    "registryid",
    "principal",
    "identifiers",
    "\"aws\"",
];

/// How many bytes may lie between a marker and the number for the two to be beside each other.
const MARKER_REACH: usize = 40;

const ACCOUNT_NUMBER_DIGITS: usize = 12;
const ACCESS_KEY_PREFIXES: [&[u8]; 2] = [b"AKIA", b"ASIA"];
const ACCESS_KEY_LENGTH: usize = 20;

/// What `.gitignore` must keep out of the repository, each as a whole line.
const REQUIRED_IGNORES: [&str; 14] = [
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
    "*.tfvars.json",
    "*.tfplan",
    "tfplan",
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
const IGNORED_FILES: [&str; 4] = ["lcov.info", ".DS_Store", "crash.log", "backend.hcl"];

/// Files the repository ignores at one path from its root.
const IGNORED_PATHS: [&str; 2] = ["deploy/bench/aws/ssh_config", "deploy/bench/aws/.envrc"];

/// What a saved plan, a zip holding the whole state, begins with and always names.
const ZIP_MAGIC: &str = "PK\u{3}\u{4}";
const PLAN_ENTRY: &str = "tfplan";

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
        if name.ends_with(".tfvars") || name.ends_with(".tfvars.json") {
            Some(Self::Tfvars)
        } else if name.ends_with(".tfstate") || name.contains(".tfstate.") {
            Some(Self::Tfstate)
        } else if name == ".terraform.lock.hcl" {
            Some(Self::ProviderLock)
        } else if name == PLAN_ENTRY || name.ends_with(".tfplan") {
            Some(Self::Plan)
        } else {
            None
        }
    }

    /// A saved plan is named as its writer pleases; what it holds is not.
    fn of_content(text: &str) -> Option<Self> {
        (text.starts_with(ZIP_MAGIC) && text.contains(PLAN_ENTRY)).then_some(Self::Plan)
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
    pub(crate) staged: bool,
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
    pub(crate) staged: BTreeMap<PathBuf, String>,
    pub(crate) source: Source,
}

pub(crate) fn check(
    files: &BTreeMap<PathBuf, String>,
    _staged: &BTreeMap<PathBuf, String>,
) -> Report {
    let mut violations = Vec::new();
    for (path, text) in files {
        let name = path.file_name().map(|name| name.to_string_lossy());
        let kind = name
            .as_deref()
            .and_then(ForbiddenFile::of)
            .or_else(|| ForbiddenFile::of_content(text));
        if let Some(kind) = kind {
            violations.push(Violation {
                file: path.clone(),
                finding: Finding::ForbiddenFile(kind),
                staged: false,
            });
            continue;
        }
        violations.extend(scan_text(text).into_iter().map(|finding| Violation {
            file: path.clone(),
            finding,
            staged: false,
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
            staged: false,
        })
}

fn scan_text(text: &str) -> Vec<Finding> {
    let mut found = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line_number = index + 1;
        let line = url_decoded(line.as_bytes());
        let lowered = line.to_ascii_lowercase();
        let arns = arn_account_fields(&lowered);
        if !arns.is_empty() {
            found.push(Finding::Arn { line: line_number });
        }
        if has_account_number_beside_marker(&line, &lowered, &arns) {
            found.push(Finding::AccountNumber { line: line_number });
        }
        if has_access_key_id(&line) {
            found.push(Finding::AccessKeyId { line: line_number });
        }
    }
    found
}

/// `line` with the colon and the slash that a URL writes as `%3A` and `%2F` put back, so that an ARN in a query string
/// reads as one.
fn url_decoded(line: &[u8]) -> Vec<u8> {
    let mut decoded = Vec::with_capacity(line.len());
    let mut rest = line;
    while let Some((&byte, tail)) = rest.split_first() {
        let escaped = match (byte, tail) {
            (b'%', [b'3', low, ..]) if low.eq_ignore_ascii_case(&b'a') => Some(b':'),
            (b'%', [b'2', low, ..]) if low.eq_ignore_ascii_case(&b'f') => Some(b'/'),
            _ => None,
        };
        if let Some(plain) = escaped {
            decoded.push(plain);
            rest = tail.get(2..).unwrap_or_default();
        } else {
            decoded.push(byte);
            rest = tail;
        }
    }
    decoded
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
            b'"' | b'\'' | b'`' | b',' | b')' | b'<' | b'>' | b';' | b'\\' | b'[' | b']'
        )
}

/// Where each ARN prefix of the lowercased `line` begins: not inside a longer word, so `warn:` and `learn:` have none.
fn arn_starts(line: &[u8]) -> impl Iterator<Item = usize> + '_ {
    occurrences(line, ARN_PREFIX).filter(|at| {
        at.checked_sub(1)
            .and_then(|before| line.get(before))
            .is_none_or(|byte| !byte.is_ascii_alphanumeric())
    })
}

/// How far into `rest` the next colon lies, outside any `${...}`, where a partition or a region may hold spaces,
/// quotes and colons; none when an ARN terminator or the end of the line comes first.
fn length_to_colon(rest: &[u8]) -> Option<usize> {
    let mut depth = 0_usize;
    for (at, byte) in rest.iter().enumerate() {
        match byte {
            b'{' => depth += 1,
            b'}' => depth = depth.saturating_sub(1),
            b':' if depth == 0 => return Some(at),
            byte if depth == 0 && ends_arn(*byte) => return None,
            _ => {}
        }
    }
    None
}

/// The byte span of the account field of the ARN that begins at `start`, when it is a 12-digit number which is not a
/// placeholder. The partition is whatever it is: `aws`, `aws-cn`, or an interpolation.
fn account_field(line: &[u8], start: usize) -> Option<(usize, usize)> {
    let mut at = start;
    for _ in 0..ARN_FIELDS_BEFORE_ACCOUNT {
        at += length_to_colon(line.get(at..)?)? + 1;
    }
    let rest = line.get(at..)?;
    let length = rest
        .iter()
        .position(|byte| matches!(byte, b':' | b'{' | b'}') || ends_arn(*byte))
        .unwrap_or(rest.len());
    let account = rest.get(..length)?;
    let is_account = account.len() == ACCOUNT_NUMBER_DIGITS
        && account.iter().all(u8::is_ascii_digit)
        && !is_placeholder_account(account);
    is_account.then_some((at, at + length))
}

/// The byte spans of the account fields of the ARNs of the lowercased `line` that hold a 12-digit number which is
/// not a placeholder.
fn arn_account_fields(line: &[u8]) -> Vec<(usize, usize)> {
    arn_starts(line)
        .filter_map(|start| account_field(line, start))
        .collect()
}

/// A 12-digit number of a line: where it is, and its digits.
struct AccountNumber {
    start: usize,
    end: usize,
    digits: Vec<u8>,
}

fn is_digits(chunk: &[u8]) -> bool {
    chunk.first().is_some_and(u8::is_ascii_digit)
}

/// The byte a group separator is, when `chunk` is nothing else.
fn group_separator(chunk: &[u8]) -> Option<u8> {
    match chunk {
        [separator @ (b'-' | b' ')] => Some(*separator),
        _ => None,
    }
}

/// The maximal runs of exactly twelve digits that no letter touches, and the console's groups of three times four
/// digits, joined by one dash or space each, which no letter touches and no further group continues.
fn account_numbers(line: &[u8]) -> Vec<AccountNumber> {
    let mut chunks: Vec<(usize, &[u8])> = Vec::new();
    let mut offset = 0;
    for chunk in line.chunk_by(|a, b| a.is_ascii_digit() == b.is_ascii_digit()) {
        chunks.push((offset, chunk));
        offset += chunk.len();
    }
    let chunk_at = |index: usize| chunks.get(index).map(|(_, chunk)| *chunk);
    let touches_letter = |before: Option<&[u8]>, after: Option<&[u8]>| {
        before
            .and_then(<[u8]>::last)
            .is_some_and(u8::is_ascii_alphabetic)
            || after
                .and_then(<[u8]>::first)
                .is_some_and(u8::is_ascii_alphabetic)
    };
    let mut numbers = Vec::new();
    for (index, (start, chunk)) in chunks.iter().enumerate() {
        let before = index.checked_sub(1).and_then(chunk_at);
        if chunk.len() == ACCOUNT_NUMBER_DIGITS
            && is_digits(chunk)
            && !touches_letter(before, chunk_at(index + 1))
        {
            numbers.push(AccountNumber {
                start: *start,
                end: start + chunk.len(),
                digits: chunk.to_vec(),
            });
            continue;
        }
        let groups: Option<Vec<&[u8]>> = (0..5).map(|step| chunk_at(index + step)).collect();
        let Some([first, dash, second, dash_again, third]) = groups.as_deref() else {
            continue;
        };
        let after = chunk_at(index + 5);
        let is_triple = [first, second, third]
            .iter()
            .all(|group| group.len() == 4 && is_digits(group))
            && group_separator(dash).is_some()
            && group_separator(dash) == group_separator(dash_again);
        let continued_before = before.and_then(group_separator).is_some() && index >= 2;
        let continued_after =
            after.and_then(group_separator).is_some() && chunk_at(index + 6).is_some();
        if is_triple && !continued_before && !continued_after && !touches_letter(before, after) {
            numbers.push(AccountNumber {
                start: *start,
                end: start
                    + first.len()
                    + dash.len()
                    + second.len()
                    + dash_again.len()
                    + third.len(),
                digits: [*first, *second, *third].concat(),
            });
        }
    }
    numbers
}

fn has_account_number_beside_marker(
    line: &[u8],
    lowered: &[u8],
    claimed_by_an_arn: &[(usize, usize)],
) -> bool {
    let markers: Vec<(usize, usize)> = ACCOUNT_MARKERS
        .iter()
        .flat_map(|marker| {
            occurrences(lowered, marker.as_bytes()).map(|at| (at, at + marker.len()))
        })
        .chain(arn_starts(lowered).map(|at| (at, at + ARN_PREFIX.len())))
        .collect();
    account_numbers(line).into_iter().any(|number| {
        !claimed_by_an_arn.contains(&(number.start, number.end))
            && !is_placeholder_account(&number.digits)
            && markers.iter().any(|(marker_start, marker_end)| {
                let gap = if number.end <= *marker_start {
                    marker_start - number.end
                } else {
                    number.start.saturating_sub(*marker_end)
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

/// The files to scan. Git is asked first, through `ls_files`, and what it lists is the repository: what is staged and
/// what is not yet, never what is ignored. Where git cannot be asked (the dev container sees a worktree whose git
/// directory is outside its mount) the tree is walked, leaving out every path the repository must ignore; with
/// `require_git` that fallback is an error, so a CI run can never be quietly weaker than the listing it was meant to
/// scan.
pub(crate) fn collect(
    root: &Path,
    ls_files: impl FnOnce(&Path) -> io::Result<Vec<u8>>,
    _index_edits: impl FnOnce(&Path) -> io::Result<BTreeMap<PathBuf, Vec<u8>>>,
    require_git: bool,
) -> io::Result<Scanned> {
    match ls_files(root) {
        Ok(listing) => Ok(Scanned {
            files: read_listed(root, &listing)?,
            staged: BTreeMap::new(),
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
                staged: BTreeMap::new(),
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
            && !IGNORED_PATHS
                .iter()
                .any(|ignored| path == Path::new(ignored))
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
