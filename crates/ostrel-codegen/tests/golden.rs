//! The stub of the example contract, as a reviewer reads it. `OSTREL_UPDATE_GOLDEN=1` rewrites the
//! golden file from the generator; a review reads the diff.

use std::fs;
use std::path::{Path, PathBuf};

use ostrel_codegen::contract::Contract;
use ostrel_codegen::parameters::RustStubParameters;
use ostrel_codegen::rust::{GeneratedFile, generate};
use ostrel_proto::canonical_descriptor_set::canonicalize;
use prost::Message as _;
use prost_types::FileDescriptorSet;
use prost_types::compiler::CodeGeneratorRequest;

const CONTRACT_FILE: &str = "acme/orders/v1/orders.proto";
const GOLDEN_STUB: &str = "tests/golden/acme.orders.v1.ostrel.rs";
const UPDATE: &str = "OSTREL_UPDATE_GOLDEN";

#[test]
fn the_example_contract_generates_the_golden_stub() {
    let files = example_files();
    let golden = crate_path(GOLDEN_STUB);
    let generated = files[0].content();
    if std::env::var_os(UPDATE).is_some() {
        fs::write(&golden, generated).expect("the golden stub is writable");
    }
    let expected = fs::read_to_string(&golden).expect("the golden stub is readable");

    assert_same_source(generated, &expected);
}

#[test]
fn the_golden_stub_is_the_file_the_plugin_names_it() {
    let files = example_files();

    assert_eq!(
        files[0].name(),
        Path::new(GOLDEN_STUB)
            .file_name()
            .and_then(|name| name.to_str())
            .expect("the golden stub has a file name")
    );
}

#[test]
fn the_descriptor_file_of_the_example_contract_carries_what_the_registry_would_store() {
    let request = example_request();
    let canonical = canonicalize(
        &FileDescriptorSet {
            file: request.proto_file.clone(),
        }
        .encode_to_vec(),
    )
    .expect("the descriptor set canonicalises");
    let files = generate(
        &Contract::of_request(&request).expect("the example contract reads"),
        &example_parameters(),
    )
    .expect("the example contract generates");

    let descriptor = files[1].content();
    assert!(
        descriptor.contains(&format!("// {}", canonical.content_hash())),
        "the descriptor file does not name the content hash {}",
        canonical.content_hash()
    );
    assert!(
        descriptor.len() > canonical.as_bytes().len() * 4,
        "the descriptor file is shorter than the escaped bytes it carries"
    );
}

fn example_files() -> Vec<GeneratedFile> {
    generate(
        &Contract::of_request(&example_request()).expect("the example contract reads"),
        &example_parameters(),
    )
    .expect("the example contract generates")
}

fn example_parameters() -> RustStubParameters {
    "lang=rust,rust_messages_path=crate::pb"
        .parse()
        .expect("the example parameters parse")
}

/// The request `protoc` sends for the example contract, with `ostrel/options.proto` and the well-known
/// types resolved from the repository.
fn example_request() -> CodeGeneratorRequest {
    let mut compiler = protox::Compiler::new([crate_path("contracts"), crate_path("../../proto")])
        .expect("the include paths exist");
    compiler
        .include_imports(true)
        .include_source_info(true)
        .open_file(CONTRACT_FILE)
        .expect("the example contract compiles");
    CodeGeneratorRequest {
        file_to_generate: vec![CONTRACT_FILE.to_owned()],
        parameter: Some("lang=rust,rust_messages_path=crate::pb".to_owned()),
        proto_file: compiler.file_descriptor_set().file,
        compiler_version: None,
    }
}

fn crate_path(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

/// Fails on the first line that differs, so a reviewer reads one line instead of two files.
#[track_caller]
fn assert_same_source(generated: &str, expected: &str) {
    for (line, (left, right)) in generated.lines().zip(expected.lines()).enumerate() {
        assert_eq!(
            left,
            right,
            "line {} of the generated stub differs from {GOLDEN_STUB}; run with {UPDATE}=1 to \
             accept the generator's output",
            line + 1
        );
    }
    assert_eq!(
        generated.lines().count(),
        expected.lines().count(),
        "the generated stub and {GOLDEN_STUB} are of different length; run with {UPDATE}=1 to \
         accept the generator's output"
    );
    assert_eq!(generated, expected);
}
