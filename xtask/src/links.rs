//! The check that every intra-repository link of the Markdown files resolves.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

/// The one file that carries link-shaped text standing for "a link goes here", and the exact targets it uses there.
/// Nothing else is exempt, so a new placeholder is a change to these two lines.
const PLACEHOLDER_FILE: &str = "docs/adr/template.md";
const PLACEHOLDER_TARGETS: [&str; 2] = ["…", "NNNN-title.md"];

/// Directories under the root that the repository ignores.
const IGNORED_AT_ROOT: [&str; 5] = ["target", "dist", "coverage", "capture", ".brief"];

/// Files the repository ignores at any depth.
const IGNORED_FILES: [&str; 2] = ["lcov.info", ".DS_Store"];

/// Directories the repository ignores at any depth.
const IGNORED_ANYWHERE: [&str; 6] = [
    ".git",
    "node_modules",
    "build",
    ".gradle",
    ".venv",
    "__pycache__",
];

/// A link as written in a Markdown file: the 1-based line it is on and its target, verbatim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Link {
    pub(crate) line: usize,
    pub(crate) target: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Problem {
    MissingFile,
    EscapesRepository,
    MissingAnchor,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Violation {
    pub(crate) file: PathBuf,
    pub(crate) line: usize,
    pub(crate) target: String,
    pub(crate) resolved: PathBuf,
    pub(crate) problem: Problem,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}: {}: ",
            self.file.display(),
            self.line,
            self.target
        )?;
        match self.problem {
            Problem::MissingFile => f.write_str("no such file"),
            Problem::EscapesRepository => f.write_str("leaves the repository"),
            Problem::MissingAnchor => write!(
                f,
                "no heading of {} has the anchor #{}",
                self.resolved.display(),
                split_target(&self.target).1
            ),
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Report {
    pub(crate) files: usize,
    pub(crate) links: usize,
    pub(crate) violations: Vec<Violation>,
}

impl Report {
    pub(crate) fn is_ok(&self) -> bool {
        self.violations.is_empty()
    }
}

pub(crate) fn plural(count: usize, noun: &str) -> String {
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
        let links = plural(self.links, "intra-repository link");
        if self.is_ok() {
            write!(
                f,
                "{}, {links}: every one resolves",
                plural(self.files, "Markdown file")
            )
        } else {
            let broken = self.violations.len();
            let verb = if broken == 1 { "does" } else { "do" };
            write!(f, "{broken} of {links} {verb} not resolve")
        }
    }
}

/// The lines of a Markdown text outside fenced code blocks, with their 1-based numbers. A fence closes with its own
/// character in at least its own length; one left open runs to the end of the text.
pub(crate) fn prose_lines(markdown: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut open: Option<(char, usize)> = None;
    markdown
        .lines()
        .enumerate()
        .filter_map(move |(index, line)| {
            let fence = fence_of(line);
            match (open, fence) {
                (None, Some(found)) => {
                    open = Some((found.0, found.1));
                    None
                }
                (Some((mark, length)), Some((candidate, run, closing)))
                    if candidate == mark && run >= length && closing =>
                {
                    open = None;
                    None
                }
                (Some(_), _) => None,
                (None, None) => Some((index + 1, line)),
            }
        })
}

/// The fence character, the length of its run, and whether nothing but spaces follows the run. A backtick run with a
/// backtick after it is inline code, not a fence.
fn fence_of(line: &str) -> Option<(char, usize, bool)> {
    let rest = line.trim_start_matches(' ');
    if line.len() - rest.len() > 3 {
        return None;
    }
    let mark = rest.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let after = rest.trim_start_matches(mark);
    let run = rest.chars().count() - after.chars().count();
    let inline_code = mark == '`' && after.contains('`');
    (run >= 3 && !inline_code).then(|| (mark, run, after.trim().is_empty()))
}

/// The GitHub anchor of a heading's text: the rendered text, lowercased, keeping letters, digits, `-` and `_`, with
/// every space a hyphen.
pub(crate) fn slug(heading: &str) -> String {
    let mut text = heading.to_owned();
    while let Some((before, after)) = text.split_once("](") {
        let Some((outside, label)) = before.rsplit_once('[') else {
            break;
        };
        let Some((_, rest)) = after.split_once(')') else {
            break;
        };
        text = format!("{outside}{label}{rest}");
    }
    rendered_text(&text)
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' '))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

/// The text a heading renders as: `<tag>`s are dropped, a code span keeps its content literally, and the `_` that
/// open and close emphasis are not text, while one inside a word, alone or never closed is.
fn rendered_text(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut literal = vec![false; chars.len()];
    let mut dropped = vec![false; chars.len()];
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        let rest = chars.get(at..).unwrap_or_default();
        if c == '`' {
            let length = rest.iter().take_while(|c| **c == '`').count();
            let closing = (at + length..chars.len()).find(|start| {
                chars.get(start.wrapping_sub(1)) != Some(&'`')
                    && chars.iter().skip(*start).take_while(|c| **c == '`').count() == length
            });
            if let Some(close) = closing {
                mark(&mut literal, at + length, close);
                at = close + length;
                continue;
            }
            at += length;
            continue;
        }
        let opens_tag = c == '<'
            && rest
                .get(1)
                .is_some_and(|n| n.is_ascii_alphabetic() || *n == '/');
        if let Some(end) = opens_tag
            .then(|| rest.iter().position(|c| *c == '>'))
            .flatten()
        {
            mark(&mut dropped, at, at + end + 1);
            at += end + 1;
            continue;
        }
        at += 1;
    }
    let before = |index: usize| index.checked_sub(1).and_then(|i| chars.get(i));
    let opens = |index: usize| {
        !before(index).is_some_and(|c| c.is_alphanumeric())
            && chars.get(index + 1).is_some_and(|c| !c.is_whitespace())
    };
    let closes = |index: usize| {
        before(index).is_some_and(|c| !c.is_whitespace())
            && !chars.get(index + 1).is_some_and(|c| c.is_alphanumeric())
    };
    let inert: Vec<bool> = literal
        .iter()
        .zip(&dropped)
        .map(|(a, b)| *a || *b)
        .collect();
    let is_mark = |index: usize| {
        chars.get(index) == Some(&'_') && !inert.get(index).copied().unwrap_or(false)
    };
    let mut open: Option<usize> = None;
    for index in 0..chars.len() {
        if !is_mark(index) {
            continue;
        }
        if let (Some(start), true) = (open, closes(index)) {
            mark(&mut dropped, start, start + 1);
            mark(&mut dropped, index, index + 1);
            open = None;
        } else if open.is_none() && opens(index) {
            open = Some(index);
        }
    }
    chars
        .iter()
        .enumerate()
        .filter(|(index, _)| !dropped.get(*index).copied().unwrap_or(false))
        .map(|(_, c)| *c)
        .collect()
}

fn mark(flags: &mut [bool], from: usize, to: usize) {
    for flag in flags.iter_mut().skip(from).take(to.saturating_sub(from)) {
        *flag = true;
    }
}

/// The anchors of the headings of a Markdown text, in order. A repeat takes the next numeric suffix that no earlier
/// anchor holds, as github-slugger does.
pub(crate) fn headings(markdown: &str) -> Vec<String> {
    let mut taken: HashMap<String, usize> = HashMap::new();
    prose_lines(markdown)
        .filter_map(|(_, line)| heading_text(line))
        .map(|text| {
            let base = slug(&text);
            let mut anchor = base.clone();
            while taken.contains_key(&anchor) {
                let count = taken.entry(base.clone()).or_insert(0);
                *count += 1;
                anchor = format!("{base}-{count}");
            }
            taken.insert(anchor.clone(), 0);
            anchor
        })
        .collect()
}

fn heading_text(line: &str) -> Option<String> {
    let rest = line.trim_start_matches(' ');
    if line.len() - rest.len() > 3 {
        return None;
    }
    let after = rest.trim_start_matches('#');
    let level = rest.chars().count() - after.chars().count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let text = if after.is_empty() {
        ""
    } else {
        after.strip_prefix([' ', '\t'])?
    };
    let text = text.trim();
    let without_closing = text.trim_end_matches('#');
    let text = if without_closing.is_empty() || without_closing.ends_with(' ') {
        without_closing.trim_end()
    } else {
        text
    };
    Some(text.to_owned())
}

/// Every link of a Markdown text that is to be resolved: not in a fenced block or an inline code span, not external,
/// and not one of the `exempt` placeholder targets.
pub(crate) fn links(markdown: &str, exempt: &[&str]) -> Vec<Link> {
    prose_lines(markdown)
        .flat_map(|(line, text)| {
            targets_of(&without_code_spans(text))
                .into_iter()
                .filter(|target| !exempt.contains(&target.as_str()) && !is_external(target))
                .map(move |target| Link { line, target })
        })
        .collect()
}

/// The line without its inline code spans: a run of backticks opens a span that the next run of the same length
/// closes, and a run that closes nothing is ordinary text.
pub(crate) fn without_code_spans(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let run_at = |start: usize| chars.iter().skip(start).take_while(|c| **c == '`').count();
    let mut kept = String::new();
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        if c != '`' {
            kept.push(c);
            at += 1;
            continue;
        }
        let length = run_at(at);
        let mut probe = at + length;
        let closing = loop {
            match chars.get(probe) {
                None => break None,
                Some('`') => {
                    let found = run_at(probe);
                    if found == length {
                        break Some(probe + found);
                    }
                    probe += found;
                }
                Some(_) => probe += 1,
            }
        };
        if let Some(end) = closing {
            at = end;
        } else {
            kept.extend(std::iter::repeat_n('`', length));
            at += length;
        }
    }
    kept
}

fn targets_of(line: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut remaining = line;
    while let Some((_, after)) = remaining.split_once("](") {
        remaining = match parse_target(after.trim_start()) {
            Some((target, rest)) => {
                if !target.is_empty() {
                    found.push(target.to_owned());
                }
                rest
            }
            None => after,
        };
    }
    found
}

/// The target at the start of `rest`, and how much of `rest` the link's closing parenthesis ends at.
fn parse_target(rest: &str) -> Option<(&str, &str)> {
    let (target, after) = if let Some(inner) = rest.strip_prefix('<') {
        inner.split_once('>')?
    } else {
        let mut depth = 0_usize;
        let mut end = rest.len();
        for (index, c) in rest.char_indices() {
            match c {
                '(' => depth += 1,
                ')' if depth == 0 => {
                    end = index;
                    break;
                }
                ')' => depth -= 1,
                c if c.is_whitespace() => {
                    end = index;
                    break;
                }
                _ => {}
            }
        }
        rest.split_at_checked(end)?
    };
    let trimmed = after.trim_start();
    if let Some(next) = trimmed.strip_prefix(')') {
        return Some((target, next));
    }
    let opener = trimmed.chars().next()?;
    let closer = match opener {
        '"' | '\'' => opener,
        '(' => ')',
        _ => return None,
    };
    let (_, after_title) = trimmed.strip_prefix(opener)?.split_once(closer)?;
    Some((target, after_title.trim_start().strip_prefix(')')?))
}

pub(crate) fn is_external(target: &str) -> bool {
    let Some((scheme, _)) = target.split_once(':') else {
        return false;
    };
    scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
}

/// The path and the fragment of a target, the query dropped, neither percent-decoded.
pub(crate) fn split_target(target: &str) -> (&str, &str) {
    let (path, fragment) = target.split_once('#').unwrap_or((target, ""));
    (
        path.split_once('?').map_or(path, |(path, _)| path),
        fragment,
    )
}

pub(crate) fn percent_decode(text: &str) -> String {
    let mut bytes = text.bytes();
    let mut decoded = Vec::with_capacity(text.len());
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let mut ahead = bytes.clone();
            let escaped = ahead
                .next()
                .zip(ahead.next())
                .and_then(|(high, low)| hex_pair(high, low));
            if let Some(escaped) = escaped {
                decoded.push(escaped);
                bytes = ahead;
                continue;
            }
        }
        decoded.push(byte);
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn hex_pair(high: u8, low: u8) -> Option<u8> {
    let digit = |byte: u8| char::from(byte).to_digit(16);
    u8::try_from(digit(high)? * 16 + digit(low)?).ok()
}

/// The repository-relative path a link written in `file` points at, or `None` when it climbs out of the repository.
fn resolve(file: &Path, path: &str) -> Option<PathBuf> {
    let mut resolved = PathBuf::new();
    let start = match path.strip_prefix('/') {
        Some(_) => None,
        None => file.parent(),
    };
    for component in start
        .into_iter()
        .flat_map(Path::components)
        .chain(Path::new(path.trim_start_matches('/')).components())
    {
        match component {
            Component::Normal(name) => resolved.push(name),
            Component::ParentDir => {
                if !resolved.pop() {
                    return None;
                }
            }
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
    Some(resolved)
}

/// Resolves every link of `docs`, keyed by repository-relative path, against `entries`: the files and directories the
/// repository carries. Names are compared exactly, so the verdict is the same on a case-insensitive filesystem, and
/// nothing a build left behind can be a target.
pub(crate) fn check(docs: &BTreeMap<PathBuf, String>, entries: &BTreeSet<PathBuf>) -> Report {
    let mut report = Report {
        files: docs.len(),
        ..Report::default()
    };
    for (file, text) in docs {
        let exempt: &[&str] = if file == Path::new(PLACEHOLDER_FILE) {
            &PLACEHOLDER_TARGETS
        } else {
            &[]
        };
        for link in links(text, exempt) {
            report.links += 1;
            let (path, fragment) = split_target(&link.target);
            let (path, fragment) = (percent_decode(path), percent_decode(fragment));
            let violation = |resolved: PathBuf, problem| Violation {
                file: file.clone(),
                line: link.line,
                target: link.target.clone(),
                resolved,
                problem,
            };
            let resolved = if path.is_empty() {
                Some(file.clone())
            } else {
                resolve(file, &path)
            };
            let Some(resolved) = resolved else {
                report
                    .violations
                    .push(violation(PathBuf::new(), Problem::EscapesRepository));
                continue;
            };
            let target_text = docs.get(&resolved);
            if target_text.is_none() && !entries.contains(&resolved) {
                report
                    .violations
                    .push(violation(resolved, Problem::MissingFile));
            } else if target_text.is_some_and(|text| {
                !fragment.is_empty() && !headings(text).contains(&fragment.to_lowercase())
            }) {
                report
                    .violations
                    .push(violation(resolved, Problem::MissingAnchor));
            }
        }
    }
    report
}

/// What the repository carries under a root: the text of its Markdown files and every file and directory, keyed by
/// path relative to the root.
#[derive(Debug, Default)]
pub(crate) struct Carried {
    pub(crate) docs: BTreeMap<PathBuf, String>,
    pub(crate) entries: BTreeSet<PathBuf>,
}

/// Walks `root` for what the repository carries. Git is not asked, because the dev container cannot reach the
/// worktree's git directory; the directories and files the repository ignores are skipped by name instead, so what a
/// build or a tool left behind is not carried. Symlinks are carried as entries and never followed.
pub(crate) fn collect(root: &Path) -> io::Result<Carried> {
    let mut found = Carried::default();
    walk(root, Path::new(""), &mut found)?;
    Ok(found)
}

fn walk(root: &Path, relative: &Path, found: &mut Carried) -> io::Result<()> {
    for entry in fs::read_dir(root.join(relative))? {
        let entry = entry?;
        let name = entry.file_name();
        let path = relative.join(&name);
        let name = name.to_string_lossy();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            let ignored = IGNORED_ANYWHERE.contains(&name.as_ref())
                || (relative.as_os_str().is_empty() && IGNORED_AT_ROOT.contains(&name.as_ref()));
            if !ignored {
                found.entries.insert(path.clone());
                walk(root, &path, found)?;
            }
        } else if !IGNORED_FILES.contains(&name.as_ref()) {
            found.entries.insert(path.clone());
            if kind.is_file() && name.ends_with(".md") {
                found
                    .docs
                    .insert(path.clone(), fs::read_to_string(root.join(&path))?);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "links_test.rs"]
mod links_test;
