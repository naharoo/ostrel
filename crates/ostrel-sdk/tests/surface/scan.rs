//! Reads the public items of the sdk's sources and finds the foreign types they name.
//!
//! What it reads: every `pub` item of a source file (not `pub(crate)`): a function by its signature, a struct
//! by its public fields, an enum and a trait whole, a type alias, a constant and a re-export. A name is
//! foreign when it is a path of `tonic`, `prost`, `prost_types`, `h2` or `hyper`, a type of the generated
//! wire messages (`ostrel_gateway_proto::ostrel::...`), or a type the file imports from one of them. What it does
//! not read: the impls of a trait, whose methods have no `pub`, and items a macro expands to.

use std::path::{Path, PathBuf};

const FOREIGN_CRATES: [&str; 5] = ["tonic", "prost", "prost_types", "h2", "hyper"];
const GENERATED_WIRE: &str = "ostrel_gateway_proto::ostrel::";

/// A public item of a source file that names a foreign type.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Leak {
    pub(crate) file: String,
    pub(crate) line: usize,
    pub(crate) item: String,
}

/// The foreign types named by the public items of one source file.
pub(crate) fn leaks_of(file: &str, source: &str) -> Vec<Leak> {
    let lines: Vec<&str> = source.lines().collect();
    let imports = Imports::of(&lines);
    let mut leaks = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if !line.trim_start().starts_with("pub ") {
            continue;
        }
        let Some(item) = lines.get(index..).and_then(public_item) else {
            continue;
        };
        if imports.are_named_by(&item) {
            leaks.push(Leak {
                file: file.to_owned(),
                line: index + 1,
                item,
            });
        }
    }
    leaks
}

/// What a file imports from a foreign crate or from the generated wire messages: the types by name and the
/// modules by the name they are given.
struct Imports {
    type_names: Vec<String>,
    module_aliases: Vec<String>,
}

impl Imports {
    fn of(lines: &[&str]) -> Self {
        let mut imports = Self {
            type_names: Vec::new(),
            module_aliases: Vec::new(),
        };
        let mut statement = String::new();
        for line in lines {
            let code = without_comment(line).trim();
            if statement.is_empty() && !code.starts_with("use ") {
                continue;
            }
            statement.push(' ');
            statement.push_str(code);
            if code.ends_with(';') {
                imports.read(
                    statement
                        .trim()
                        .trim_start_matches("use ")
                        .trim_end_matches(';'),
                );
                statement.clear();
            }
        }
        imports
    }

    fn read(&mut self, path: &str) {
        let first = path.trim_start_matches(|c: char| c == ':' || c.is_whitespace());
        let foreign = FOREIGN_CRATES
            .iter()
            .any(|name| first.starts_with(&format!("{name}::")) || first == *name)
            || first.starts_with(GENERATED_WIRE);
        if !foreign {
            return;
        }
        let words = identifiers(path);
        let mut after_as = false;
        for (position, word) in words.iter().enumerate() {
            let given_away = words.get(position + 1).is_some_and(|next| next == "as");
            if !given_away && word.starts_with(|c: char| c.is_ascii_uppercase()) {
                self.type_names.push(word.clone());
            } else if !given_away && after_as {
                self.module_aliases.push(word.clone());
            }
            after_as = word == "as";
        }
    }

    fn are_named_by(&self, item: &str) -> bool {
        FOREIGN_CRATES
            .iter()
            .any(|name| has_path_prefix(item, name))
            || item.contains(GENERATED_WIRE)
            || self
                .module_aliases
                .iter()
                .any(|alias| has_path_prefix(item, alias))
            || self.type_names.iter().any(|name| has_word(item, name))
    }
}

fn without_comment(line: &str) -> &str {
    line.split("//").next().unwrap_or("")
}

fn identifiers(text: &str) -> Vec<String> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty() && !word.starts_with(|c: char| c.is_ascii_digit()))
        .map(str::to_owned)
        .collect()
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Whether `name::` occurs in `text` as a whole path segment.
fn has_path_prefix(text: &str, name: &str) -> bool {
    let needle = format!("{name}::");
    text.match_indices(&needle).any(|(at, _)| {
        text.get(..at)
            .and_then(|head| head.chars().next_back())
            .is_none_or(|last| !is_word_char(last))
    })
}

fn has_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(at, _)| {
        let last = text.get(..at).and_then(|head| head.chars().next_back());
        let next = text
            .get(at + word.len()..)
            .and_then(|tail| tail.chars().next());
        last.is_none_or(|c| !is_word_char(c)) && next.is_none_or(|c| !is_word_char(c))
    })
}

/// The text of the public item that starts at the first of `lines`, as far as it is public: a function up to
/// its body, a struct with its public fields, an enum or a trait whole, anything else up to its `;`.
fn public_item(lines: &[&str]) -> Option<String> {
    let text = joined_item_text(lines);
    let kind = item_kind(&text)?;
    match kind {
        "fn" => Some(text.get(..end_of_signature(&text)?)?.trim_end().to_owned()),
        "struct" => public_struct(&text),
        "enum" => public_enum(&text),
        "trait" | "union" => {
            let open = text.find('{')?;
            Some(text.get(..=closing(&text, open)?)?.to_owned())
        }
        "mod" => None,
        _ => Some(text.get(..statement_end(&text)?)?.trim_end().to_owned()),
    }
}

fn joined_item_text(lines: &[&str]) -> String {
    lines
        .iter()
        .take(400)
        .map(|line| without_comment(line).trim())
        .filter(|line| !line.is_empty() && !line.starts_with("#["))
        .collect::<Vec<_>>()
        .join(" ")
}

fn public_enum(text: &str) -> Option<String> {
    let open = text.find('{')?;
    let body = text.get(open + 1..closing(text, open)?)?;
    let payloads: Vec<&str> = variants(body).into_iter().map(without_name).collect();
    Some(format!(
        "{} {{ {} }}",
        text.get(..open)?.trim_end(),
        payloads.join(", ")
    ))
}

fn item_kind(text: &str) -> Option<&str> {
    let mut words = text.split_whitespace().skip(1).peekable();
    while let Some(word) = words.peek().copied() {
        let modifier = matches!(word, "async" | "unsafe" | "extern")
            || word.starts_with('"')
            || (word == "const"
                && words
                    .clone()
                    .nth(1)
                    .is_some_and(|next| matches!(next, "fn" | "unsafe" | "async")));
        if !modifier {
            return Some(word);
        }
        words.next();
    }
    None
}

fn end_of_signature(text: &str) -> Option<usize> {
    let mut depth = 0_i32;
    for (at, c) in text.char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            '{' | ';' if depth == 0 => return Some(at),
            _ => {}
        }
    }
    None
}

fn statement_end(text: &str) -> Option<usize> {
    let mut depth = 0_i32;
    for (at, c) in text.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ';' if depth == 0 => return Some(at),
            _ => {}
        }
    }
    None
}

/// The index of the bracket that closes the one at `open`.
fn closing(text: &str, open: usize) -> Option<usize> {
    let mut depth = 0_i32;
    for (at, c) in text.char_indices().skip_while(|(at, _)| *at < open) {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}

fn public_struct(text: &str) -> Option<String> {
    let first = text.find(['{', '(', ';'])?;
    let header = text.get(..first)?.trim_end();
    match text.get(first..)?.chars().next()? {
        '{' => {
            let body = text.get(first + 1..closing(text, first)?)?;
            Some(format!("{header} {{ {} }}", public_fields(body).join(", ")))
        }
        '(' => {
            let body = text.get(first + 1..closing(text, first)?)?;
            Some(format!("{header}({});", public_fields(body).join(", ")))
        }
        _ => Some(header.to_owned()),
    }
}

/// The variants of an enum body, each with its name and what it carries.
fn variants(body: &str) -> Vec<&str> {
    split_top_level(body)
        .into_iter()
        .map(str::trim)
        .filter(|variant| !variant.is_empty())
        .collect()
}

/// A variant without its own name, which is not a type the enum names.
fn without_name(variant: &str) -> &str {
    let name_end = variant
        .find(|c: char| !is_word_char(c))
        .unwrap_or(variant.len());
    variant.get(name_end..).unwrap_or("")
}

fn public_fields(body: &str) -> Vec<String> {
    split_top_level(body)
        .into_iter()
        .map(|field| field.trim().to_owned())
        .filter(|field| field.starts_with("pub "))
        .collect()
}

fn split_top_level(body: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0_i32;
    let mut start = 0;
    let mut previous = ' ';
    for (at, c) in body.char_indices() {
        match c {
            '(' | '[' | '{' | '<' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            '>' if previous != '-' => depth -= 1,
            ',' if depth == 0 => {
                parts.extend(body.get(start..at));
                start = at + 1;
            }
            _ => {}
        }
        previous = c;
    }
    parts.extend(body.get(start..));
    parts
}

/// The foreign types named by the public items of every source file under `root`.
pub(crate) fn leaks_under(root: &Path) -> std::io::Result<Vec<Leak>> {
    let mut leaks = Vec::new();
    for path in sources_under(root)? {
        let source = std::fs::read_to_string(&path)?;
        leaks.extend(leaks_of(&path.display().to_string(), &source));
    }
    Ok(leaks)
}

fn sources_under(root: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut sources = Vec::new();
    for entry in std::fs::read_dir(root)? {
        let path = entry?.path();
        if path.is_dir() {
            sources.extend(sources_under(&path)?);
            continue;
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        let is_test_source = name.ends_with("_test.rs") || name == "test_support.rs";
        let is_rust = path.extension().is_some_and(|extension| extension == "rs");
        if is_rust && !is_test_source {
            sources.push(path);
        }
    }
    sources.sort();
    Ok(sources)
}

#[cfg(test)]
mod scanner_test {
    use super::*;

    fn items_named(source: &str) -> Vec<String> {
        leaks_of("sample.rs", source)
            .into_iter()
            .map(|leak| leak.item)
            .collect()
    }

    #[test]
    fn a_public_function_that_returns_a_foreign_path_is_a_leak() {
        let source = "impl Identity {\n    pub fn attributes(&self) -> Option<&prost_types::Struct> {\n        None\n    }\n}\n";

        assert_eq!(
            leaks_of("sample.rs", source),
            vec![Leak {
                file: "sample.rs".to_owned(),
                line: 2,
                item: "pub fn attributes(&self) -> Option<&prost_types::Struct>".to_owned(),
            }]
        );
    }

    #[test]
    fn a_signature_over_several_lines_is_read_whole() {
        let source =
            "pub fn start(\n    first: u8,\n    second: &tonic::Status,\n) -> u8 {\n    0\n}\n";

        assert_eq!(
            items_named(source),
            ["pub fn start( first: u8, second: &tonic::Status, ) -> u8"]
        );
    }

    #[test]
    fn an_array_length_in_a_signature_does_not_end_it() {
        let source = "pub fn id(bytes: [u8; 4]) -> h2::Reason {\n    todo()\n}\n";

        assert_eq!(
            items_named(source),
            ["pub fn id(bytes: [u8; 4]) -> h2::Reason"]
        );
    }

    #[test]
    fn each_of_the_five_crates_is_foreign() {
        for name in ["tonic", "prost", "prost_types", "h2", "hyper"] {
            let source = format!("pub type Alias = {name}::Thing;\n");

            assert_eq!(items_named(&source).len(), 1, "{name}");
        }
    }

    #[test]
    fn a_generated_wire_message_is_foreign() {
        let source =
            "pub use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, OutcomeCode};\n";

        assert_eq!(items_named(source).len(), 1);
    }

    #[test]
    fn a_type_the_file_imports_from_a_foreign_crate_is_foreign_where_a_public_item_names_it() {
        let source = "use tonic::{Code, Status};\n\npub fn status() -> Status {\n    todo()\n}\n";

        assert_eq!(items_named(source), ["pub fn status() -> Status"]);
    }

    #[test]
    fn a_type_the_file_imports_from_the_generated_wire_is_foreign() {
        let source = "use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome as WireOutcome, Final};\n\npub struct Holder {\n    pub outcome: WireOutcome,\n}\n";

        assert_eq!(
            items_named(source),
            ["pub struct Holder { pub outcome: WireOutcome }"]
        );
    }

    #[test]
    fn a_name_that_only_contains_an_imported_name_is_not_foreign() {
        let source = "use tonic::Status;\n\npub fn f() -> StatusRead {\n    todo()\n}\n";

        assert_eq!(items_named(source), Vec::<String>::new());
    }

    #[test]
    fn a_variant_named_like_an_imported_foreign_type_is_not_a_use_of_it() {
        let source = "use ostrel_gateway_proto::ostrel::gateway::v1::{Final, Outcome};\n\npub enum Kind {\n    Final,\n    Outcome(u8),\n}\n";

        assert_eq!(items_named(source), Vec::<String>::new());
    }

    #[test]
    fn a_type_the_sdk_defines_beside_an_import_renamed_away_is_not_foreign() {
        let source = "use ostrel_gateway_proto::ostrel::gateway::v1::BranchResult as WireBranchResult;\n\npub struct BranchResult {\n    pub group: String,\n}\n";

        assert_eq!(items_named(source), Vec::<String>::new());
    }

    #[test]
    fn the_name_an_import_is_given_is_foreign() {
        let source = "use ostrel_gateway_proto::ostrel::gateway::v1::BranchResult as WireBranchResult;\n\npub fn branch() -> WireBranchResult {\n    todo()\n}\n";

        assert_eq!(items_named(source), ["pub fn branch() -> WireBranchResult"]);
    }

    #[test]
    fn a_module_an_import_is_given_a_name_is_a_foreign_path() {
        let source = "use ostrel_gateway_proto::ostrel::gateway::v1 as wire;\n\npub fn reason() -> wire::RejectReason {\n    todo()\n}\n";

        assert_eq!(
            items_named(source),
            ["pub fn reason() -> wire::RejectReason"]
        );
    }

    #[test]
    fn a_crate_private_item_is_not_read() {
        let source =
            "pub(crate) fn f(status: tonic::Status) {}\npub(super) type A = prost::Message;\n";

        assert_eq!(items_named(source), Vec::<String>::new());
    }

    #[test]
    fn a_private_field_of_a_public_struct_is_not_read() {
        let source = "pub struct Timeout {\n    wire: prost_types::Duration,\n    pub seconds: u64,\n}\npub struct Tuple(prost_types::Duration);\n";

        assert_eq!(items_named(source), Vec::<String>::new());
    }

    #[test]
    fn a_public_field_of_a_public_struct_is_read() {
        let source = "pub struct Timeout {\n    pub wire: prost_types::Duration,\n}\npub struct Tuple(pub tonic::Status);\n";

        assert_eq!(
            items_named(source),
            [
                "pub struct Timeout { pub wire: prost_types::Duration }",
                "pub struct Tuple(pub tonic::Status);"
            ]
        );
    }

    #[test]
    fn every_variant_field_of_a_public_enum_is_read() {
        let source = "pub enum Broken {\n    Closed,\n    Rpc { code: tonic::Code },\n}\n";

        assert_eq!(items_named(source).len(), 1);
    }

    #[test]
    fn a_comment_that_mentions_a_foreign_crate_is_not_read() {
        let source = "/// Wraps a `tonic::Status` for the caller.\npub fn f() {\n    // a prost_types::Struct goes here\n}\n";

        assert_eq!(items_named(source), Vec::<String>::new());
    }

    #[test]
    fn the_body_of_a_public_function_is_not_read() {
        let source = "pub fn f() {\n    let status = tonic::Status::ok(\"\");\n}\n";

        assert_eq!(items_named(source), Vec::<String>::new());
    }

    #[test]
    fn a_public_item_of_the_sdk_that_names_no_foreign_type_is_not_a_leak() {
        let source = "pub use crate::codes::{Executed, OutcomeCode};\npub struct Failure {\n    pub code: OutcomeCode,\n}\npub const LIMIT: u32 = 4;\n";

        assert_eq!(items_named(source), Vec::<String>::new());
    }

    #[test]
    fn the_line_of_a_leak_is_the_line_of_its_pub() {
        let source = "\n\n\npub type A = h2::Error;\n";

        assert_eq!(
            leaks_of("sample.rs", source).first().map(|leak| leak.line),
            Some(4)
        );
    }
}
