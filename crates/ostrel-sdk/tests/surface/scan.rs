//! Reads the public items of the sdk's sources and finds the foreign types they name.
//!
//! What it reads: every `pub` item of a source file (not `pub(crate)`): a function by its signature, a struct
//! by its public fields, an enum and a trait whole, a type alias, a constant and a re-export. A name is
//! foreign when it is a path of `tonic`, `prost`, `prost_types`, `h2` or `hyper`, a type of the generated
//! wire messages (`ostrel_proto::ostrel::...`), or a type the file imports from one of them. What it does
//! not read: the impls of a trait, whose methods have no `pub`, and items a macro expands to.

use std::path::{Path, PathBuf};

const FOREIGN_CRATES: [&str; 5] = ["tonic", "prost", "prost_types", "h2", "hyper"];
const GENERATED_WIRE: &str = "ostrel_proto::ostrel::";

/// A public item of a source file that names a foreign type.
#[derive(Debug, PartialEq, Eq)]
pub struct Leak {
    pub file: String,
    pub line: usize,
    pub item: String,
}

/// The foreign types named by the public items of one source file.
pub fn leaks_of(file: &str, source: &str) -> Vec<Leak> {
    let _ = (file, source);
    Vec::new()
}

/// The foreign types named by the public items of every source file under `root`.
pub fn leaks_under(root: &Path) -> std::io::Result<Vec<Leak>> {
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
        if name.ends_with(".rs") && !is_test_source {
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
        let source = "pub use ostrel_proto::ostrel::gateway::v1::{Executed, OutcomeCode};\n";

        assert_eq!(items_named(source).len(), 1);
    }

    #[test]
    fn a_type_the_file_imports_from_a_foreign_crate_is_foreign_where_a_public_item_names_it() {
        let source = "use tonic::{Code, Status};\n\npub fn status() -> Status {\n    todo()\n}\n";

        assert_eq!(items_named(source), ["pub fn status() -> Status"]);
    }

    #[test]
    fn a_type_the_file_imports_from_the_generated_wire_is_foreign() {
        let source = "use ostrel_proto::ostrel::gateway::v1::{Outcome as WireOutcome, Final};\n\npub struct Holder {\n    pub outcome: WireOutcome,\n}\n";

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
                "pub struct Timeout { pub wire: prost_types::Duration, }",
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
