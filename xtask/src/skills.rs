//! The check over the user-facing agent skills under `skills/`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use anyhow::Context;

use crate::links;

const SKILLS_DIR: &str = "skills";
const SKILL_FILE: &str = "SKILL.md";
const EVALS_FILE: &str = "EVALS.md";
const LICENSE: &str = "Apache-2.0";
const TOP_LEVEL_KEYS: [&str; 4] = ["name", "description", "license", "metadata"];
const MAX_NAME: usize = 64;
const MAX_DESCRIPTION: usize = 1024;
const MAX_LINES: usize = 500;

/// The forms in which a SKILL.md may name the version, `@` standing for it: the skill rows of
/// `scripts/version-lines.tsv`, which the release rewrites. Any other line that names a version would ship stale.
const MOVABLE_FORMS: [&str; 3] = [
    "  version: \"@\"",
    "**Written for Ostrel v@.**",
    "naharoo/ostrel/v@/",
];

/// The texts after which a version is named; each occurrence must sit inside a movable form.
const VERSION_PREFIXES: [&str; 4] = [
    "naharoo/ostrel/v",
    "naharoo/ostrel/",
    "Ostrel v",
    "naharoo/ostrel:",
];

/// Files a file manager leaves behind at any depth.
const IGNORED_FILES: [&str; 1] = [".DS_Store"];

/// Why YAML reads a plain value as something other than one string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlainFault {
    ColonSpace,
    SpaceHash,
    Indicator(char),
}

impl fmt::Display for PlainFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ColonSpace => {
                f.write_str("containing a `:` that ends it or is followed by a space")
            }
            Self::SpaceHash => f.write_str("containing ` #`, which YAML reads as a comment"),
            Self::Indicator(c) => write!(f, "starting with the indicator `{c}`"),
        }
    }
}

/// The characters that start something other than a plain string, apart from the quotes and the block scalars.
const INDICATORS: [char; 10] = ['[', '{', '*', '&', '!', '%', '@', '`', '|', '>'];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Problem {
    NoSkills,
    NoSkillFile,
    StrayFile,
    Symlink,
    NoFrontmatter,
    UnclosedFrontmatter,
    MalformedLine,
    TabIndentation,
    UnknownEscape(char),
    NestedMetadata(String),
    PlainScalar {
        key: String,
        fault: PlainFault,
    },
    BlockScalar(String),
    DuplicateKey(String),
    UnknownKey(String),
    MissingKey(&'static str),
    NameDirectoryMismatch {
        name: String,
        directory: String,
    },
    BadName(String),
    NameTooLong(usize),
    EmptyDescription,
    DescriptionTooLong(usize),
    WrongLicense(String),
    WrongVersion {
        found: String,
        expected: String,
    },
    TooLong,
    VersionOutsideSkillFile {
        occurrence: String,
    },
    StaleVersion {
        occurrence: String,
        expected: String,
    },
    SeveralVersionsOnALine,
    NestedSkillFile,
    UnmovableVersion {
        occurrence: String,
    },
    MetadataVersionNotMovable {
        expected: String,
    },
    LeavesSkill(String),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSkills => f.write_str("holds no skill directory"),
            Self::NoSkillFile => write!(f, "has no {SKILL_FILE}"),
            Self::StrayFile => write!(
                f,
                "is not a skill directory; only {EVALS_FILE} may sit directly under {SKILLS_DIR}/"
            ),
            Self::Symlink => {
                f.write_str("is a symbolic link; an installed skill is copied as plain files")
            }
            Self::NoFrontmatter => f.write_str("does not start with a --- frontmatter fence"),
            Self::UnclosedFrontmatter => {
                f.write_str("the frontmatter fence opened on line 1 is never closed")
            }
            Self::MalformedLine => f.write_str(
                "frontmatter line is not `key: value`, an indented `key: value` of metadata, or a comment",
            ),
            Self::TabIndentation => {
                f.write_str("frontmatter line is indented with a tab; YAML allows only spaces")
            }
            Self::UnknownEscape(c) => write!(
                f,
                "double-quoted value has the escape `\\{c}`; only `\\\"` and `\\\\` are accepted"
            ),
            Self::NestedMetadata(key) => write!(
                f,
                "`{key}` is nested more than one level under metadata; metadata holds flat `key: value` lines"
            ),
            Self::PlainScalar { key, fault } => {
                write!(f, "`{key}` is a plain value {fault}; double-quote the value")
            }
            Self::BlockScalar(key) => {
                write!(f, "`{key}` is a block scalar; write the value on one line")
            }
            Self::DuplicateKey(key) => write!(f, "`{key}` is set twice"),
            Self::UnknownKey(key) => write!(
                f,
                "unknown frontmatter key `{key}`; the allowed keys are {}",
                TOP_LEVEL_KEYS.join(", ")
            ),
            Self::MissingKey(key) => write!(f, "`{key}` is missing"),
            Self::NameDirectoryMismatch { name, directory } => {
                write!(f, "name `{name}` differs from the directory name `{directory}`")
            }
            Self::BadName(name) => write!(
                f,
                "name `{name}` is not lowercase letters and digits in groups joined by single hyphens"
            ),
            Self::NameTooLong(length) => {
                write!(f, "name is {length} characters; the limit is {MAX_NAME}")
            }
            Self::EmptyDescription => f.write_str("description is empty"),
            Self::DescriptionTooLong(length) => write!(
                f,
                "description is {length} characters; the limit is {MAX_DESCRIPTION}"
            ),
            Self::WrongLicense(found) => {
                write!(f, "license is `{found}`; it must be {LICENSE}")
            }
            Self::WrongVersion { found, expected } => write!(
                f,
                "metadata.version is `{found}`; the workspace version is {expected}"
            ),
            Self::TooLong => write!(f, "{SKILL_FILE} is longer than {MAX_LINES} lines"),
            Self::VersionOutsideSkillFile { occurrence } => write!(
                f,
                "`{occurrence}` carries a version outside a {SKILL_FILE}; the release moves only the lines version-lines.tsv names, all in {SKILL_FILE} files"
            ),
            Self::StaleVersion {
                occurrence,
                expected,
            } => write!(f, "`{occurrence}` is not the workspace version {expected}"),
            Self::SeveralVersionsOnALine => f.write_str(
                "more than one version on this line; the release moves only the first of a line",
            ),
            Self::NestedSkillFile => write!(
                f,
                "is a {SKILL_FILE} below the root of its skill; an installer would install it as a second, unchecked skill"
            ),
            Self::UnmovableVersion { occurrence } => write!(
                f,
                "`{occurrence}` is a version the release does not move; a {SKILL_FILE} names a version only as {}",
                forms_with("X.Y.Z")
            ),
            Self::MetadataVersionNotMovable { expected } => write!(
                f,
                "metadata.version must be written as `{}` (two spaces, double quotes), the only form the release moves",
                MOVABLE_FORMS[0].replace('@', expected)
            ),
            Self::LeavesSkill(target) => write!(
                f,
                "link {target} leaves the skill directory; an installed skill is copied out of the repository (links in code blocks and code spans are not checked)"
            ),
        }
    }
}

/// The movable forms with `version` in them, as an enumeration for a message.
fn forms_with(version: &str) -> String {
    let forms: Vec<String> = MOVABLE_FORMS
        .iter()
        .map(|form| format!("`{}`", form.replace('@', version)))
        .collect();
    match forms.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        _ => forms.join(""),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Violation {
    pub(crate) file: PathBuf,
    pub(crate) line: Option<usize>,
    pub(crate) problem: Problem,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(f, "{}:{line}: {}", self.file.display(), self.problem),
            None => write!(f, "{}: {}", self.file.display(), self.problem),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Report {
    pub(crate) version: String,
    pub(crate) skills: usize,
    pub(crate) files: usize,
    pub(crate) violations: Vec<Violation>,
}

impl Report {
    pub(crate) fn is_ok(&self) -> bool {
        self.violations.is_empty()
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for violation in &self.violations {
            writeln!(f, "{violation}")?;
        }
        if self.is_ok() {
            write!(
                f,
                "{}, {}: every rule holds at version {}",
                links::plural(self.skills, "skill"),
                links::plural(self.files, "file"),
                self.version
            )
        } else {
            f.write_str(&links::plural(self.violations.len(), "violation"))
        }
    }
}

/// What `skills/` carries, keyed by path relative to the repository root: its directories, the text of its files
/// and the symbolic links it holds.
#[derive(Debug, Default)]
pub(crate) struct Tree {
    pub(crate) dirs: BTreeSet<PathBuf>,
    pub(crate) files: BTreeMap<PathBuf, String>,
    pub(crate) symlinks: BTreeSet<PathBuf>,
}

/// One frontmatter entry and the 1-based line it is on.
struct Entry {
    key: String,
    value: String,
    line: usize,
    raw: String,
}

struct Frontmatter {
    top: Vec<Entry>,
    metadata: Vec<Entry>,
    problems: Vec<(usize, Problem)>,
}

impl Frontmatter {
    fn top(&self, key: &str) -> Option<&Entry> {
        self.top.iter().find(|entry| entry.key == key)
    }

    fn metadata(&self, key: &str) -> Option<&Entry> {
        self.metadata.iter().find(|entry| entry.key == key)
    }
}

enum Scalar {
    Value(String),
    Block,
    Malformed,
    Plain(PlainFault),
    UnknownEscape(char),
}

/// The value written after a key: plain, double-quoted (`\"` and `\\` escape) or single-quoted (`''` is a quote).
fn scalar(raw: &str) -> Scalar {
    let text = raw.trim();
    if matches!(text, ">" | "|" | ">-" | "|-" | ">+" | "|+") {
        return Scalar::Block;
    }
    let Some(quote) = text.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
        return match plain_fault(raw, text) {
            Some(fault) => Scalar::Plain(fault),
            None => Scalar::Value(text.to_owned()),
        };
    };
    let mut value = String::new();
    let mut chars = text.chars().skip(1);
    while let Some(c) = chars.next() {
        match (c, quote) {
            ('\\', '"') => match chars.next() {
                Some(escaped @ ('"' | '\\')) => value.push(escaped),
                Some(other) => return Scalar::UnknownEscape(other),
                None => return Scalar::Malformed,
            },
            (c, quote) if c == quote => {
                if quote == '\'' && chars.clone().next() == Some('\'') {
                    chars.next();
                    value.push('\'');
                } else {
                    return if chars.all(char::is_whitespace) {
                        Scalar::Value(value)
                    } else {
                        Scalar::Malformed
                    };
                }
            }
            (c, _) => value.push(c),
        }
    }
    Scalar::Malformed
}

/// What makes YAML read the plain `text`, written after `raw` of a key, as more than one string.
fn plain_fault(raw: &str, text: &str) -> Option<PlainFault> {
    if text.contains(": ") || text.ends_with(':') {
        Some(PlainFault::ColonSpace)
    } else if raw.contains(" #") {
        Some(PlainFault::SpaceHash)
    } else {
        text.chars()
            .next()
            .filter(|c| INDICATORS.contains(c))
            .map(PlainFault::Indicator)
    }
}

/// The `key` and the text after it of a `key: value` line: the first colon that ends the line or is followed by
/// whitespace.
fn key_value(line: &str) -> Option<(&str, &str)> {
    let (key, rest) = line.split_once(':')?;
    let key = key.trim();
    let separated = rest.is_empty() || rest.starts_with(char::is_whitespace);
    (separated && !key.is_empty() && !key.contains(char::is_whitespace)).then_some((key, rest))
}

/// The value after `key:`, or why it cannot be read as one string.
fn value_of(key: &str, rest: &str) -> Result<String, Problem> {
    match scalar(rest) {
        Scalar::Value(value) => Ok(value),
        Scalar::Block => Err(Problem::BlockScalar(key.to_owned())),
        Scalar::Malformed => Err(Problem::MalformedLine),
        Scalar::Plain(fault) => Err(Problem::PlainScalar {
            key: key.to_owned(),
            fault,
        }),
        Scalar::UnknownEscape(escape) => Err(Problem::UnknownEscape(escape)),
    }
}

fn parse_frontmatter(text: &str) -> Result<Frontmatter, Problem> {
    let mut lines = text.lines().enumerate();
    if lines.next().map(|(_, line)| line.trim_end()) != Some("---") {
        return Err(Problem::NoFrontmatter);
    }
    let mut body = Vec::new();
    let mut closed = false;
    for (index, line) in lines {
        if line.trim_end() == "---" {
            closed = true;
            break;
        }
        body.push((index + 1, line));
    }
    if !closed {
        return Err(Problem::UnclosedFrontmatter);
    }
    let mut parsed = Frontmatter {
        top: Vec::new(),
        metadata: Vec::new(),
        problems: Vec::new(),
    };
    let mut in_metadata = false;
    let mut metadata_indent: Option<usize> = None;
    for (line, text) in body {
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let leading = text.strip_suffix(text.trim_start()).unwrap_or_default();
        if leading.contains('\t') {
            parsed.problems.push((line, Problem::TabIndentation));
            continue;
        }
        let indented = !leading.is_empty();
        let Some((key, rest)) = key_value(trimmed) else {
            parsed.problems.push((line, Problem::MalformedLine));
            continue;
        };
        if indented && !in_metadata {
            parsed.problems.push((line, Problem::MalformedLine));
            continue;
        }
        if indented {
            match metadata_indent {
                None => metadata_indent = Some(leading.len()),
                Some(first) if leading.len() > first => {
                    parsed
                        .problems
                        .push((line, Problem::NestedMetadata(key.to_owned())));
                    continue;
                }
                Some(first) if leading.len() < first => {
                    parsed.problems.push((line, Problem::MalformedLine));
                    continue;
                }
                Some(_) => {}
            }
        } else {
            in_metadata = key == "metadata" && rest.trim().is_empty();
            metadata_indent = None;
            if key == "metadata" && !in_metadata {
                parsed.problems.push((line, Problem::MalformedLine));
                continue;
            }
        }
        let value = match value_of(key, rest) {
            Ok(value) => value,
            Err(problem) => {
                parsed.problems.push((line, problem));
                continue;
            }
        };
        let entries = if indented {
            &mut parsed.metadata
        } else {
            &mut parsed.top
        };
        if entries.iter().any(|entry| entry.key == key) {
            parsed
                .problems
                .push((line, Problem::DuplicateKey(key.to_owned())));
        } else {
            entries.push(Entry {
                key: key.to_owned(),
                value,
                line,
                raw: text.to_owned(),
            });
        }
    }
    Ok(parsed)
}

fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name.split('-').all(|word| {
            !word.is_empty()
                && word
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

fn check_frontmatter(
    directory: &str,
    version: &str,
    frontmatter: &Frontmatter,
    mut report: impl FnMut(Option<usize>, Problem),
) {
    for (line, problem) in &frontmatter.problems {
        report(Some(*line), problem.clone());
    }
    for entry in &frontmatter.top {
        if !TOP_LEVEL_KEYS.contains(&entry.key.as_str()) {
            report(Some(entry.line), Problem::UnknownKey(entry.key.clone()));
        }
    }
    match frontmatter.top("name") {
        None => report(None, Problem::MissingKey("name")),
        Some(name) => {
            let length = name.value.chars().count();
            if !is_name(&name.value) {
                report(Some(name.line), Problem::BadName(name.value.clone()));
            }
            if length > MAX_NAME {
                report(Some(name.line), Problem::NameTooLong(length));
            }
            if name.value != directory {
                report(
                    Some(name.line),
                    Problem::NameDirectoryMismatch {
                        name: name.value.clone(),
                        directory: directory.to_owned(),
                    },
                );
            }
        }
    }
    match frontmatter.top("description") {
        None => report(None, Problem::MissingKey("description")),
        Some(description) => {
            let length = description.value.chars().count();
            if description.value.trim().is_empty() {
                report(Some(description.line), Problem::EmptyDescription);
            } else if length > MAX_DESCRIPTION {
                report(Some(description.line), Problem::DescriptionTooLong(length));
            }
        }
    }
    match frontmatter.top("license") {
        None => report(None, Problem::MissingKey("license")),
        Some(license) if license.value != LICENSE => {
            report(
                Some(license.line),
                Problem::WrongLicense(license.value.clone()),
            );
        }
        Some(_) => {}
    }
    match frontmatter.metadata("version") {
        None => report(None, Problem::MissingKey("metadata.version")),
        Some(found) => {
            if found.value != version {
                report(
                    Some(found.line),
                    Problem::WrongVersion {
                        found: found.value.clone(),
                        expected: version.to_owned(),
                    },
                );
            }
            if !found
                .raw
                .contains(&MOVABLE_FORMS[0].replace('@', &found.value))
            {
                report(
                    Some(found.line),
                    Problem::MetadataVersionNotMovable {
                        expected: version.to_owned(),
                    },
                );
            }
        }
    }
}

/// The three-component version at the start of `text`, with its pre-release if it has one, and no trailing `.` or
/// `-` of the sentence it ends.
fn semver_token(text: &str) -> Option<&str> {
    let mut rest = text;
    for part in 0..3 {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        rest = rest.get(digits..)?;
        if part < 2 {
            rest = rest.strip_prefix('.')?;
        }
    }
    if let Some(tail) = rest.strip_prefix('-') {
        let length = tail
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
            .count();
        rest = tail.get(length..)?;
    }
    Some(text.strip_suffix(rest)?.trim_end_matches(['.', '-']))
}

/// A version a line names: the whole occurrence, the version alone, and where the occurrence sits in the line.
struct Named<'line> {
    occurrence: String,
    token: &'line str,
    span: std::ops::Range<usize>,
}

impl Named<'_> {
    /// Whether the release would move it: the occurrence sits inside a movable form written with its own version.
    fn is_movable(&self, line: &str) -> bool {
        MOVABLE_FORMS.iter().any(|form| {
            let instance = form.replace('@', self.token);
            line.match_indices(&instance)
                .any(|(at, _)| at <= self.span.start && self.span.end <= at + instance.len())
        })
    }
}

/// Every version a line names, in the order it names them.
fn versions_on(line: &str) -> Vec<Named<'_>> {
    let mut found: Vec<Named<'_>> = VERSION_PREFIXES
        .iter()
        .flat_map(|prefix| {
            line.match_indices(prefix).filter_map(move |(at, _)| {
                let after = line.get(at + prefix.len()..)?;
                let token = semver_token(after)?;
                Some(Named {
                    occurrence: format!("{prefix}{token}"),
                    token,
                    span: at..at + prefix.len() + token.len(),
                })
            })
        })
        .collect();
    found.sort_by_key(|named| named.span.start);
    found
}

/// The problems of the versions a text names, with their 1-based lines.
fn version_problems(text: &str, is_skill_file: bool, version: &str) -> Vec<(usize, Problem)> {
    let mut problems = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        let named = versions_on(line);
        for found in &named {
            let occurrence = found.occurrence.clone();
            if !is_skill_file {
                problems.push((number, Problem::VersionOutsideSkillFile { occurrence }));
            } else if !found.is_movable(line) {
                problems.push((number, Problem::UnmovableVersion { occurrence }));
            } else if found.token != version {
                problems.push((
                    number,
                    Problem::StaleVersion {
                        occurrence,
                        expected: version.to_owned(),
                    },
                ));
            }
        }
        if is_skill_file && named.len() > 1 {
            problems.push((number, Problem::SeveralVersionsOnALine));
        }
    }
    problems
}

/// The first target of the text after a reference definition's `]:`: angle-bracketed, or up to a space.
fn first_target(text: &str) -> Option<&str> {
    let text = text.trim();
    let target = match text.strip_prefix('<') {
        Some(inner) => inner.split('>').next(),
        None => text.split_whitespace().next(),
    };
    target.filter(|target| !target.is_empty())
}

/// The text after `]:` of a reference definition (`[label]: target`) that opens `line`, indented by at most three
/// spaces. A footnote (`[^note]:`) is not one.
fn definition_rest(line: &str) -> Option<&str> {
    let text = line.trim_start_matches(' ');
    if line.len() - text.len() > 3 {
        return None;
    }
    let (label, rest) = text.strip_prefix('[')?.split_once("]:")?;
    (!label.is_empty() && !label.starts_with('^') && !label.contains(['[', ']'])).then_some(rest)
}

/// The values of the `href` and `src` attributes written in `line`, quoted either way or not at all.
fn attribute_targets(line: &str) -> Vec<&str> {
    let lower = line.to_ascii_lowercase();
    let mut found = Vec::new();
    for attribute in ["href", "src"] {
        for (at, _) in lower.match_indices(attribute) {
            let preceded = line
                .get(..at)
                .and_then(|before| before.chars().next_back())
                .is_some_and(char::is_whitespace);
            let Some(after) = line.get(at + attribute.len()..) else {
                continue;
            };
            let Some(value) = after
                .trim_start()
                .strip_prefix('=')
                .map(str::trim_start)
                .filter(|_| preceded)
            else {
                continue;
            };
            let target = match value.chars().next() {
                Some(quote @ ('"' | '\'')) => {
                    value.get(1..).and_then(|rest| rest.split(quote).next())
                }
                _ => value.split(|c: char| c.is_whitespace() || c == '>').next(),
            };
            found.extend(target.filter(|target| !target.is_empty()));
        }
    }
    found
}

/// Every target a Markdown file points at that is not external: inline links, reference definitions and `href` and
/// `src` attributes. As in `links::links`, nothing in a fenced code block or an inline code span is a link.
fn targets(text: &str) -> Vec<links::Link> {
    let mut found = links::links(text, &[]);
    let prose: Vec<(usize, String)> = links::prose_lines(text)
        .map(|(number, line)| (number, links::without_code_spans(line)))
        .collect();
    for (position, (number, line)) in prose.iter().enumerate() {
        let mut named: Vec<(usize, &str)> = attribute_targets(line)
            .into_iter()
            .map(|target| (*number, target))
            .collect();
        if let Some(rest) = definition_rest(line) {
            if rest.trim().is_empty() {
                named.extend(
                    prose
                        .get(position + 1)
                        .filter(|(next, _)| *next == number + 1)
                        .and_then(|(next, below)| {
                            first_target(below).map(|target| (*next, target))
                        }),
                );
            } else {
                named.extend(first_target(rest).map(|target| (*number, target)));
            }
        }
        found.extend(
            named
                .into_iter()
                .filter(|(_, target)| !links::is_external(target))
                .map(|(line, target)| links::Link {
                    line,
                    target: target.to_owned(),
                }),
        );
    }
    found
}

/// Whether `target`, written in a file at `from` below the skill root, climbs out of the skill directory.
fn leaves_skill(from: &Path, target: &str) -> bool {
    if target.starts_with('/') {
        return true;
    }
    let mut depth = from.parent().map_or(0, |dir| dir.components().count());
    for component in Path::new(target).components() {
        match component {
            Component::Normal(_) => depth += 1,
            Component::ParentDir => match depth.checked_sub(1) {
                Some(shallower) => depth = shallower,
                None => return true,
            },
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return true,
        }
    }
    false
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

/// Checks `tree` against every rule of the skills, at the workspace `version`.
pub(crate) fn check(version: &str, tree: &Tree) -> Report {
    let root = Path::new(SKILLS_DIR);
    let mut violations = Vec::new();
    let mut add = |file: &Path, line: Option<usize>, problem: Problem| {
        violations.push(Violation {
            file: file.to_path_buf(),
            line,
            problem,
        });
    };

    let skill_dirs: Vec<&PathBuf> = tree
        .dirs
        .iter()
        .filter(|dir| dir.parent() == Some(root))
        .collect();
    if skill_dirs.is_empty() {
        add(root, None, Problem::NoSkills);
    }
    for file in tree.files.keys().filter(|file| file.parent() == Some(root)) {
        if name_of(file) != EVALS_FILE {
            add(file, None, Problem::StrayFile);
        }
    }
    for link in &tree.symlinks {
        add(link, None, Problem::Symlink);
    }

    for dir in &skill_dirs {
        let skill_file = dir.join(SKILL_FILE);
        let Some(text) = tree.files.get(&skill_file) else {
            add(dir, None, Problem::NoSkillFile);
            continue;
        };
        match parse_frontmatter(text) {
            Err(problem) => add(&skill_file, Some(1), problem),
            Ok(frontmatter) => {
                check_frontmatter(&name_of(dir), version, &frontmatter, |line, problem| {
                    add(&skill_file, line, problem);
                });
            }
        }
        if text.lines().count() > MAX_LINES {
            add(&skill_file, Some(MAX_LINES + 1), Problem::TooLong);
        }
    }

    for file in tree.files.keys().filter(|file| name_of(file) == SKILL_FILE) {
        let owner = file
            .ancestors()
            .skip(1)
            .find(|dir| dir.parent() == Some(root));
        if owner.is_some_and(|dir| file.parent() != Some(dir)) {
            add(file, None, Problem::NestedSkillFile);
        }
    }

    for (file, text) in &tree.files {
        let is_skill_file =
            file.parent().and_then(Path::parent) == Some(root) && name_of(file) == SKILL_FILE;
        for (line, problem) in version_problems(text, is_skill_file, version) {
            add(file, Some(line), problem);
        }
    }

    for (file, text) in &tree.files {
        let skill_dir = file
            .ancestors()
            .skip(1)
            .find(|dir| dir.parent() == Some(root));
        let within = skill_dir.and_then(|dir| file.strip_prefix(dir).ok());
        let is_markdown = file.extension().is_some_and(|extension| extension == "md");
        let (true, Some(within)) = (is_markdown, within) else {
            continue;
        };
        for link in targets(text) {
            let (path, _) = links::split_target(&link.target);
            let path = links::percent_decode(path);
            if !path.is_empty() && leaves_skill(within, &path) {
                add(file, Some(link.line), Problem::LeavesSkill(link.target));
            }
        }
    }

    violations
        .sort_by_key(|violation| (violation.file.clone(), violation.line.unwrap_or(usize::MAX)));
    Report {
        version: version.to_owned(),
        skills: skill_dirs.len(),
        files: tree.files.len(),
        violations,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VersionError {
    Unreadable,
    Absent,
}

impl fmt::Display for VersionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unreadable => "the root Cargo.toml is not valid TOML",
            Self::Absent => "the root Cargo.toml has no [workspace.package] version",
        })
    }
}

impl std::error::Error for VersionError {}

/// The `version` of `[workspace.package]` in the text of the root manifest.
pub(crate) fn workspace_version(manifest: &str) -> Result<String, VersionError> {
    let manifest: toml::Table =
        toml::from_str(manifest).map_err(|_unreadable| VersionError::Unreadable)?;
    manifest
        .get("workspace")
        .and_then(|workspace| workspace.get("package"))
        .and_then(|package| package.get("version"))
        .and_then(toml::Value::as_str)
        .map(str::to_owned)
        .ok_or(VersionError::Absent)
}

/// Walks `root/skills`. Symbolic links are recorded and never followed; a file that is not text is carried as its
/// lossy text, which holds no version.
pub(crate) fn collect(root: &Path) -> io::Result<Tree> {
    let mut tree = Tree::default();
    tree.dirs.insert(PathBuf::from(SKILLS_DIR));
    walk(root, Path::new(SKILLS_DIR), &mut tree)?;
    Ok(tree)
}

fn walk(root: &Path, relative: &Path, tree: &mut Tree) -> io::Result<()> {
    for entry in fs::read_dir(root.join(relative))? {
        let entry = entry?;
        let name = entry.file_name();
        let path = relative.join(&name);
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            tree.symlinks.insert(path);
        } else if kind.is_dir() {
            tree.dirs.insert(path.clone());
            walk(root, &path, tree)?;
        } else if !IGNORED_FILES.contains(&name.to_string_lossy().as_ref()) {
            let text = String::from_utf8_lossy(&fs::read(root.join(&path))?).into_owned();
            tree.files.insert(path, text);
        }
    }
    Ok(())
}

/// Checks the skills under `root` against the version of its root manifest.
pub(crate) fn run(root: &Path) -> anyhow::Result<Report> {
    let manifest = root.join("Cargo.toml");
    let text = fs::read_to_string(&manifest)
        .with_context(|| format!("cannot read {}", manifest.display()))?;
    let version = workspace_version(&text)?;
    let tree = collect(root)
        .with_context(|| format!("cannot read the skills under {}", root.display()))?;
    Ok(check(&version, &tree))
}

#[cfg(test)]
#[path = "skills_test.rs"]
mod skills_test;
