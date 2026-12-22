//! The check that no file the repository holds identifies an AWS account: an account number beside a marker, an ARN
//! with an account field, an access key id, a variables, state, saved plan or provider lock file, or a `.gitignore`
//! that no longer keeps those files out.
//!
//! What is scanned is a map of repository-relative path to text, so the check never touches the repository; where it
//! comes from is [`collect`].

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// Account numbers that name no account: the all-zero id the fake KMS uses and the ids AWS's own documentation uses.
const PLACEHOLDER_ACCOUNTS: [&str; 4] = [
    "000000000000",
    "123456789012",
    "111122223333",
    "444455556666",
];

/// The suffix of the access key id AWS's own documentation uses.
const PLACEHOLDER_KEY_SUFFIX: &[u8] = b"EXAMPLE";

/// Where an ARN begins, lowercase. It begins a word: `warn:` and `learn:` do not carry it.
const ARN_PREFIX: &[u8] = b"arn:";

/// The ARN fields before the account: the prefix itself, the partition, the service and the region.
const ARN_FIELDS_BEFORE_ACCOUNT: usize = 4;

/// Text, lowercase, that marks a 12-digit number near it as an account number, besides [`ARN_PREFIX`]: the word, the
/// hosts a console address carries, and the attributes and keys that take a bare account id.
const ACCOUNT_MARKERS: [&str; 14] = [
    "account",
    "owners",
    "owner-id",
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

/// The markers that also mark a number on one of the lines after them: HCL, YAML and JSON put one attribute on a
/// line, so the word and the id it takes are on two. A generic marker (`owner_id`, `identifiers`) is never read
/// across lines, since it would reach what it does not mean.
const BLOCK_MARKERS: [&str; 4] = ["account", "principal", "owners", "owner-id"];

/// How many lines after a block marker a number written as a value is still its account: a condition, a principal or
/// an AMI lookup opens and holds its id within that many.
const BLOCK_REACH_LINES: usize = 4;

/// How many bytes may lie between a marker and the number for the two to be beside each other.
const MARKER_REACH: usize = 40;

const ACCOUNT_NUMBER_DIGITS: usize = 12;

/// The bytes before the last group of a UUID: the hyphen, the four digits of the group before it, and its hyphen.
const UUID_PREVIOUS_GROUP_BYTES: usize = 6;
const ACCESS_KEY_PREFIXES: [&[u8]; 2] = [b"AKIA", b"ASIA"];
const ACCESS_KEY_LENGTH: usize = 20;

/// What `.gitignore` must keep out of the repository, each as a whole line.
const REQUIRED_IGNORES: [&str; 15] = [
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
    "mutants.out/",
];
const GITIGNORE: &str = ".gitignore";

/// The most a file is read: a profile or a capture is not slurped whole, and what lies beyond is not scanned.
const MAX_SCANNED_BYTES: usize = 4 * 1024 * 1024;

/// How much of a file is looked at for a NUL byte, which makes it binary and leaves it unread, unless it is a zip.
const BINARY_SNIFF_BYTES: usize = 8192;

/// How many times an escaped line is decoded, so that `%253A` reads as `:`.
const DECODE_ROUNDS: usize = 3;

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
        let file = if self.staged {
            format!("{} (as staged)", self.file.display())
        } else {
            self.file.display().to_string()
        };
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

fn forbidden_kind(path: &Path, text: &str) -> Option<ForbiddenFile> {
    let name = path.file_name().map(|name| name.to_string_lossy());
    name.as_deref()
        .and_then(ForbiddenFile::of)
        .or_else(|| ForbiddenFile::of_content(text))
}

/// What the files hold, and what the index holds of those whose working copy no longer says the same (`staged`):
/// a commit takes the index, so both are read.
pub(crate) fn check(
    files: &BTreeMap<PathBuf, String>,
    staged: &BTreeMap<PathBuf, String>,
) -> Report {
    let mut violations = Vec::new();
    for (copies, is_staged) in [(files, false), (staged, true)] {
        for (path, text) in copies {
            if let Some(kind) = forbidden_kind(path, text) {
                if !is_staged || !files.contains_key(path) {
                    violations.push(Violation {
                        file: path.clone(),
                        finding: Finding::ForbiddenFile(kind),
                        staged: is_staged,
                    });
                }
                continue;
            }
            violations.extend(scan_text(text).into_iter().map(|finding| Violation {
                file: path.clone(),
                finding,
                staged: is_staged,
            }));
        }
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
    let lines: Vec<Vec<u8>> = text
        .lines()
        .map(|line| url_decoded(line.as_bytes()))
        .collect();
    let lowered: Vec<Vec<u8>> = lines.iter().map(|line| line.to_ascii_lowercase()).collect();
    let opens_a_block: Vec<bool> = lowered
        .iter()
        .map(|line| {
            BLOCK_MARKERS
                .iter()
                .any(|marker| occurrences(line, marker.as_bytes()).next().is_some())
        })
        .collect();
    let mut found = Vec::new();
    for (index, (line, lowered)) in lines.iter().zip(&lowered).enumerate() {
        let line_number = index + 1;
        let arns = arn_account_fields(lowered);
        if !arns.is_empty() {
            found.push(Finding::Arn { line: line_number });
        }
        let in_a_block = opens_a_block
            .get(index.saturating_sub(BLOCK_REACH_LINES)..index)
            .is_some_and(|before| before.contains(&true));
        if has_account_number_beside_marker(line, lowered, &arns, in_a_block) {
            found.push(Finding::AccountNumber { line: line_number });
        }
        if has_access_key_id(line) {
            found.push(Finding::AccessKeyId { line: line_number });
        }
    }
    found
}

fn hex_value(byte: u8) -> Option<u8> {
    char::from(byte)
        .to_digit(16)
        .and_then(|digit| u8::try_from(digit).ok())
}

/// The byte an escape at the start of `rest` stands for, and how many bytes the escape takes.
fn unescaped(rest: &[u8]) -> Option<(u8, usize)> {
    match rest {
        [b'%', high, low, ..] => Some((hex_value(*high)? * 16 + hex_value(*low)?, 3)),
        [b'\\', b'u', digits @ ..] => {
            let digits = digits.get(..4)?;
            let value = digits.iter().try_fold(0_u32, |value, digit| {
                Some(value * 16 + u32::from(hex_value(*digit)?))
            })?;
            Some((u8::try_from(value).ok().filter(u8::is_ascii)?, 6))
        }
        [b'\\', b'n', ..] => Some((b'\n', 2)),
        [b'\\', b'r', ..] => Some((b'\r', 2)),
        [b'\\', b't', ..] => Some((b'\t', 2)),
        _ => None,
    }
}

/// `line` with one level of escapes undone: `%XX`, the ASCII `\uXXXX`, and `\n`, `\r` and `\t`.
fn decoded_once(line: &[u8]) -> Vec<u8> {
    let mut decoded = Vec::with_capacity(line.len());
    let mut at = 0;
    while let Some(&byte) = line.get(at) {
        let (plain, used) = line.get(at..).and_then(unescaped).unwrap_or((byte, 1));
        decoded.push(plain);
        at += used;
    }
    decoded
}

/// `line` with its escapes undone, so that an ARN in a query string, a JSON string or a log reads as one, and a
/// quote or a space that was escaped is a boundary again.
fn url_decoded(line: &[u8]) -> Vec<u8> {
    let mut current = line.to_vec();
    for _ in 0..DECODE_ROUNDS {
        let next = decoded_once(&current);
        if next == current {
            break;
        }
        current = next;
    }
    current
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

/// Whether the number at `start` is written as the value of something: after a quote, a bracket or a colon.
fn is_written_as_a_value(line: &[u8], start: usize) -> bool {
    line.get(..start)
        .and_then(|before| {
            before
                .iter()
                .rev()
                .find(|byte| **byte != b' ' && **byte != b'\t')
        })
        .is_some_and(|byte| matches!(byte, b'"' | b'\'' | b'[' | b':'))
}

/// Whether `start` begins the last group of a hyphenated UUID, `xxxxxxxx-xxxx-xxxx-xxxx-` before it: the ids of this
/// repository are such UUIDs, and a group of twelve digits is no account.
fn is_a_uuid_group(line: &[u8], start: usize) -> bool {
    start
        .checked_sub(UUID_PREVIOUS_GROUP_BYTES)
        .and_then(|from| line.get(from..start))
        .is_some_and(|before| {
            matches!(before, [b'-', group @ .., b'-'] if group.iter().all(u8::is_ascii_hexdigit))
        })
}

fn has_account_number_beside_marker(
    line: &[u8],
    lowered: &[u8],
    claimed_by_an_arn: &[(usize, usize)],
    in_a_block: bool,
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
            && !is_a_uuid_group(line, number.start)
            && (markers.iter().any(|(marker_start, marker_end)| {
                let gap = if number.end <= *marker_start {
                    marker_start - number.end
                } else {
                    number.start.saturating_sub(*marker_end)
                };
                gap <= MARKER_REACH
            }) || (in_a_block && is_written_as_a_value(line, number.start)))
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
/// what is not yet, never what is ignored. A commit takes the index and not the working copy, so `index_edits` gives
/// the staged bytes of every path whose working copy no longer says the same, and both are read. Where git cannot be
/// asked (the dev container sees a worktree whose git directory is outside its mount) the tree is walked, leaving out
/// what the `.gitignore` files of the tree say they ignore; with `require_git` that fallback is an error, so a CI run
/// can never be quietly weaker than the listing it was meant to scan.
pub(crate) fn collect(
    root: &Path,
    ls_files: impl FnOnce(&Path) -> io::Result<Vec<u8>>,
    index_edits: impl FnOnce(&Path) -> io::Result<BTreeMap<PathBuf, Vec<u8>>>,
    require_git: bool,
) -> io::Result<Scanned> {
    match ls_files(root) {
        Ok(listing) => Ok(Scanned {
            files: read_listed(root, &listing)?,
            staged: index_edits(root)?
                .into_iter()
                .filter_map(|(path, bytes)| Some((path, text_of(bytes)?)))
                .collect(),
            source: Source::Git,
        }),
        Err(error) if require_git => Err(io::Error::other(format!(
            "git is required here (CI) and cannot be asked: {error}"
        ))),
        Err(error) => {
            let mut files = BTreeMap::new();
            walk(root, Path::new(""), &mut Vec::new(), &mut files)?;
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

/// The text of what a file holds: at most [`MAX_SCANNED_BYTES`] of it, non-UTF-8 bytes replaced; none for a binary
/// file, which has a NUL byte at its start, unless it is a zip, whose saved plan is told by what it names.
fn text_of(mut bytes: Vec<u8>) -> Option<String> {
    bytes.truncate(MAX_SCANNED_BYTES);
    let is_binary = bytes.iter().take(BINARY_SNIFF_BYTES).any(|byte| *byte == 0);
    (!is_binary || bytes.starts_with(ZIP_MAGIC.as_bytes()))
        .then(|| String::from_utf8_lossy(&bytes).into_owned())
}

/// The text of `path` when it is a regular file; a link, a directory, a binary or a file that is gone has none.
fn read_regular(path: &Path) -> io::Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => {
            let mut bytes = Vec::new();
            fs::File::open(path)?
                .take(MAX_SCANNED_BYTES as u64)
                .read_to_end(&mut bytes)?;
            Ok(text_of(bytes))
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

/// What a line of a `.gitignore` names.
#[derive(Debug, PartialEq, Eq)]
enum Pattern {
    /// A name at any depth below the `.gitignore`.
    Name(String),
    /// A name that ends so, at any depth below the `.gitignore`: `*.swp`.
    Suffix(String),
    /// One path, from the repository root.
    Path(PathBuf),
}

/// One line of a `.gitignore` that the walk can read.
#[derive(Debug, PartialEq, Eq)]
struct IgnoreRule {
    pattern: Pattern,
    only_directories: bool,
}

impl IgnoreRule {
    fn ignores(&self, path: &Path, is_directory: bool) -> bool {
        let Some(name) = path.file_name().map(|name| name.to_string_lossy()) else {
            return false;
        };
        (is_directory || !self.only_directories)
            && match &self.pattern {
                Pattern::Name(wanted) => *wanted == name,
                Pattern::Suffix(suffix) => name.ends_with(suffix.as_str()),
                Pattern::Path(wanted) => wanted == path,
            }
    }

    /// The rules of the `.gitignore` in `dir` that the walk can read: plain names, rooted or nested paths and a
    /// leading star (`*.swp`). A line it cannot read (a star elsewhere, `?`, `[`, `\`) leaves out nothing, and a
    /// file with a negation is not read at all, so that the walk reads more than git lists and never less.
    fn parse(dir: &Path, text: &str) -> Vec<Self> {
        let lines: Vec<&str> = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .collect();
        if lines.iter().any(|line| line.starts_with('!')) {
            return Vec::new();
        }
        lines
            .into_iter()
            .filter_map(|line| {
                let only_directories = line.ends_with('/');
                let line = line.trim_end_matches('/');
                let (rooted, line) = line
                    .strip_prefix('/')
                    .map_or((false, line), |line| (true, line));
                let pattern = if let Some(suffix) = line.strip_prefix('*') {
                    let reads = !rooted && !suffix.contains(['*', '?', '[', '\\', '/']);
                    reads.then(|| Pattern::Suffix(suffix.to_owned()))?
                } else if line.contains(['*', '?', '[', '\\']) {
                    return None;
                } else if rooted || line.contains('/') {
                    Pattern::Path(dir.join(line))
                } else {
                    Pattern::Name(line.to_owned())
                };
                Some(Self {
                    pattern,
                    only_directories,
                })
            })
            .collect()
    }
}

fn walk(
    root: &Path,
    relative: &Path,
    rules: &mut Vec<IgnoreRule>,
    files: &mut BTreeMap<PathBuf, String>,
) -> io::Result<()> {
    let inherited = rules.len();
    if let Some(gitignore) = read_regular(&root.join(relative).join(GITIGNORE))? {
        rules.extend(IgnoreRule::parse(relative, &gitignore));
    }
    for entry in fs::read_dir(root.join(relative))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = relative.join(&name);
        let kind = entry.file_type()?;
        let ignored = |is_directory| rules.iter().any(|rule| rule.ignores(&path, is_directory));
        if kind.is_dir() {
            if name != ".git" && !ignored(true) {
                walk(root, &path, rules, files)?;
            }
        } else if kind.is_file()
            && !ignored(false)
            && ForbiddenFile::of(&name).is_none()
            && let Some(text) = read_regular(&root.join(&path))?
        {
            files.insert(path, text);
        }
    }
    rules.truncate(inherited);
    Ok(())
}

#[cfg(test)]
#[path = "account_guard_test.rs"]
mod account_guard_test;
