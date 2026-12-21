//! The check that every intra-repository link of the Markdown files resolves.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

/// Targets that stand for "a link goes here" in the ADR index legend and the ADR template, recognised by their exact
/// form so that a new placeholder is a change to this list.
const PLACEHOLDER_TARGETS: [&str; 2] = ["…", "NNNN-title.md"];

/// Directories under the root that the repository ignores.
const IGNORED_AT_ROOT: [&str; 5] = ["target", "dist", "coverage", "capture", ".brief"];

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
fn prose_lines(markdown: &str) -> impl Iterator<Item = (usize, &str)> {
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

/// The fence character, the length of its run, and whether nothing but spaces follows the run.
fn fence_of(line: &str) -> Option<(char, usize, bool)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let mark = rest.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let run = rest.chars().take_while(|c| *c == mark).count();
    (run >= 3).then(|| (mark, run, rest[run..].trim().is_empty()))
}

/// The GitHub anchor of a heading's text.
pub(crate) fn slug(heading: &str) -> String {
    let mut text = heading.to_owned();
    while let Some(middle) = text.find("](") {
        let Some(open) = text[..middle].rfind('[') else {
            break;
        };
        let Some(close) = text[middle..].find(')').map(|at| at + middle) else {
            break;
        };
        text = format!("{}{}{}", &text[..open], &text[open + 1..middle], &text[close + 1..]);
    }
    text.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' '))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

/// The anchors of the headings of a Markdown text, in order, repeated ones suffixed as GitHub does.
pub(crate) fn headings(markdown: &str) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    prose_lines(markdown)
        .filter_map(|(_, line)| heading_text(line))
        .map(|text| {
            let base = slug(&text);
            let count = seen.entry(base.clone()).or_insert(0);
            let anchor = if *count == 0 {
                base
            } else {
                format!("{base}-{count}")
            };
            *count += 1;
            anchor
        })
        .collect()
}

fn heading_text(line: &str) -> Option<String> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let level = rest.chars().take_while(|c| *c == '#').count();
    let text = rest[level..].strip_prefix([' ', '\t']).or_else(|| rest[level..].is_empty().then_some(""))?;
    if !(1..=6).contains(&level) {
        return None;
    }
    let text = text.trim();
    let without_closing = text.trim_end_matches('#');
    let text = if without_closing.is_empty() || without_closing.ends_with(' ') {
        without_closing.trim_end()
    } else {
        text
    };
    Some(text.to_owned())
}

/// Every link of a Markdown text that is to be resolved: not in a fenced block, not external, not a placeholder.
pub(crate) fn links(markdown: &str) -> Vec<Link> {
    prose_lines(markdown)
        .flat_map(|(line, text)| {
            targets_of(text)
                .into_iter()
                .filter(|target| !PLACEHOLDER_TARGETS.contains(&target.as_str()) && !is_external(target))
                .map(move |target| Link { line, target })
        })
        .collect()
}

fn targets_of(line: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = line[from..].find("](") {
        let start = from + at + 2;
        from = start;
        if let Some((target, end)) = parse_target(&line[start..]) {
            if !target.is_empty() {
                found.push(target);
            }
            from = start + end;
        }
    }
    found
}

/// The target at the start of `rest`, and how much of `rest` the link's closing parenthesis ends at.
fn parse_target(rest: &str) -> Option<(String, usize)> {
    let (target, after) = if let Some(inner) = rest.strip_prefix('<') {
        let close = inner.find('>')?;
        (&inner[..close], 1 + close + 1)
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
        (&rest[..end], end)
    };
    let tail = &rest[after..];
    let trimmed = tail.trim_start();
    let skipped = tail.len() - trimmed.len();
    if trimmed.starts_with(')') {
        return Some((target.to_owned(), after + skipped + 1));
    }
    let quote = trimmed.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let title_end = trimmed[1..].find(quote)? + 2;
    let closing = trimmed[title_end..].trim_start();
    closing
        .starts_with(')')
        .then(|| (target.to_owned(), rest.len() - closing.len() + 1))
}

fn is_external(target: &str) -> bool {
    let Some((scheme, _)) = target.split_once(':') else {
        return false;
    };
    scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
}

/// The path and the fragment of a target, the query dropped, neither percent-decoded.
fn split_target(target: &str) -> (&str, &str) {
    let (path, fragment) = target.split_once('#').unwrap_or((target, ""));
    (path.split_once('?').map_or(path, |(path, _)| path), fragment)
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let escaped = (bytes[index] == b'%')
            .then(|| bytes.get(index + 1..index + 3))
            .flatten()
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        if let Some(byte) = escaped {
            decoded.push(byte);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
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

/// Resolves every link of `docs`, keyed by repository-relative path; `exists` answers for what is not Markdown.
pub(crate) fn check(
    docs: &BTreeMap<PathBuf, String>,
    exists: impl Fn(&Path) -> bool,
) -> Report {
    let mut report = Report {
        files: docs.len(),
        ..Report::default()
    };
    for (file, text) in docs {
        for link in links(text) {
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
            if target_text.is_none() && !exists(&resolved) {
                report.violations.push(violation(resolved, Problem::MissingFile));
            } else if let Some(text) = target_text.filter(|_| !fragment.is_empty()) {
                if !headings(text).contains(&fragment.to_lowercase()) {
                    report.violations.push(violation(resolved, Problem::MissingAnchor));
                }
            }
        }
    }
    report
}

/// Every Markdown file under `root` that the repository tracks, keyed by its path relative to `root`. Git is not
/// asked, because the dev container cannot reach the worktree's git directory; the directories the repository
/// ignores are skipped by name instead.
pub(crate) fn collect(root: &Path) -> io::Result<BTreeMap<PathBuf, String>> {
    let mut found = BTreeMap::new();
    walk(root, Path::new(""), &mut found)?;
    Ok(found)
}

fn walk(root: &Path, relative: &Path, found: &mut BTreeMap<PathBuf, String>) -> io::Result<()> {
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
                walk(root, &path, found)?;
            }
        } else if kind.is_file() && name.ends_with(".md") {
            found.insert(path.clone(), fs::read_to_string(root.join(&path))?);
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "links_test.rs"]
mod links_test;
