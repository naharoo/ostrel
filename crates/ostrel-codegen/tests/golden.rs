//! The stub of the example contract, as a reviewer reads it. `OSTREL_UPDATE_GOLDEN=1` rewrites the
//! golden file from the generator; a review reads the diff.

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use ostrel_codegen::contract::Contract;
use ostrel_codegen::generated::GeneratedFile;
use ostrel_codegen::parameters::{
    JavaStubParameters, PythonStubParameters, RustStubParameters, TsStubParameters,
};
use ostrel_codegen::request::Request;
use ostrel_codegen::rust::generate;
use ostrel_codegen::{java, python, ts};
use ostrel_gateway_proto::canonical_descriptor_set::canonicalize;

const CONTRACT_FILE: &str = "acme/orders/v1/orders.proto";
const PARAMETER: &str = "lang=rust,rust_messages_path=crate::pb";
const GOLDEN_STUB: &str = "tests/golden/acme.orders.v1.ostrel.rs";
const JAVA_PARAMETER: &str = "lang=java,java_package=io.acme.orders";
const JAVA_GOLDEN_DIRECTORY: &str = "tests/golden/java";
const TS_PARAMETER: &str = "lang=ts";
const TS_GOLDEN_DIRECTORY: &str = "tests/golden/ts";
const KEYS_FILE: &str = "acme/keys/v1/keys.proto";
const KEYS_TS_GOLDEN_DIRECTORY: &str = "tests/golden/ts-keys";
const PYTHON_PARAMETER: &str = "lang=python";
const PYTHON_GOLDEN_DIRECTORY: &str = "tests/golden/python";
const UPDATE: &str = "OSTREL_UPDATE_GOLDEN";

#[test]
fn the_example_contract_generates_the_golden_stub() {
    let files = example_files().expect("the example contract generates");
    let golden = crate_path(GOLDEN_STUB);
    let generated = files[0].content();
    if std::env::var_os(UPDATE).is_some() {
        fs::write(&golden, generated).expect("the golden stub is writable");
    }
    let expected = fs::read_to_string(&golden).expect("the golden stub is readable");

    assert_same_source(generated, &expected, GOLDEN_STUB);
}

#[test]
fn the_golden_stub_is_the_file_the_plugin_names_it() {
    let files = example_files().expect("the example contract generates");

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
    let request = example_request().expect("the example contract compiles");
    let canonical =
        canonicalize(request.descriptor_set()).expect("the descriptor set canonicalises");
    let files = example_files().expect("the example contract generates");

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

fn example_files() -> Result<Vec<GeneratedFile>, Box<dyn Error>> {
    let parameters: RustStubParameters = PARAMETER.parse()?;
    let contract = Contract::of_request(&example_request()?)?;
    Ok(generate(&contract, &parameters)?)
}

/// The request `protoc` sends for the example contract, with `ostrel/options.proto` and the well-known
/// types resolved from the repository.
fn example_request() -> Result<Request, Box<dyn Error>> {
    example_request_with(PARAMETER)
}

fn example_request_with(parameter: &str) -> Result<Request, Box<dyn Error>> {
    let mut compiler = protox::Compiler::new([
        crate_path("../../proto/examples"),
        crate_path("../../proto"),
    ])?;
    compiler
        .include_imports(true)
        .include_source_info(true)
        .open_file(CONTRACT_FILE)?;
    Ok(Request::of(
        vec![CONTRACT_FILE.to_owned()],
        parameter.to_owned(),
        &compiler.encode_file_descriptor_set(),
    ))
}

fn crate_path(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

/// Fails on the first line that differs, so a reviewer reads one line instead of two files.
#[track_caller]
fn assert_same_source(generated: &str, expected: &str, golden: &str) {
    for (line, (left, right)) in generated.lines().zip(expected.lines()).enumerate() {
        assert_eq!(
            left,
            right,
            "line {} of the generated stub differs from {golden}; run with {UPDATE}=1 to \
             accept the generator's output",
            line + 1
        );
    }
    assert_eq!(
        generated.lines().count(),
        expected.lines().count(),
        "the generated stub and {golden} are of different length; run with {UPDATE}=1 to \
         accept the generator's output"
    );
    assert_eq!(generated, expected);
}

#[test]
fn the_example_contract_generates_the_golden_java_stubs() -> Result<(), Box<dyn Error>> {
    assert_golden_directory(&example_java_files()?, JAVA_GOLDEN_DIRECTORY)
}

/// Every generated file equals the golden of its name under `relative`, and the golden directory holds no
/// other file; `OSTREL_UPDATE_GOLDEN=1` rewrites the directory from the generator.
fn assert_golden_directory(files: &[GeneratedFile], relative: &str) -> Result<(), Box<dyn Error>> {
    let directory = crate_path(relative);
    if std::env::var_os(UPDATE).is_some() {
        for file in files {
            let path = directory.join(file.name());
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&path, file.content())?;
        }
    }

    for file in files {
        let expected = fs::read_to_string(directory.join(file.name()))?;
        assert_same_source(file.content(), &expected, file.name());
    }
    let mut names: Vec<String> = files.iter().map(|file| file.name().to_owned()).collect();
    names.sort();
    assert_eq!(
        golden_names(&directory)?,
        names,
        "the golden directory holds a file the generator no longer writes"
    );
    Ok(())
}

fn example_java_files() -> Result<Vec<GeneratedFile>, Box<dyn Error>> {
    let parameters: JavaStubParameters = JAVA_PARAMETER.parse()?;
    let request = example_request_with(JAVA_PARAMETER)?;
    let contract = Contract::of_request(&request)?;
    Ok(java::generate(&contract, &parameters)?)
}

/// The names, relative to `directory`, of every file under it.
fn golden_names(directory: &Path) -> Result<Vec<String>, Box<dyn Error>> {
    let mut names = Vec::new();
    let mut pending = vec![directory.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in fs::read_dir(&next)? {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                names.push(path.strip_prefix(directory)?.to_string_lossy().into_owned());
            }
        }
    }
    names.sort();
    Ok(names)
}

#[test]
fn the_example_contract_generates_the_golden_typescript_stub() -> Result<(), Box<dyn Error>> {
    assert_golden_directory(&example_typescript_files()?, TS_GOLDEN_DIRECTORY)
}

fn example_typescript_files() -> Result<Vec<GeneratedFile>, Box<dyn Error>> {
    let parameters: TsStubParameters = TS_PARAMETER.parse()?;
    let contract = Contract::of_request(&example_request_with(TS_PARAMETER)?)?;
    Ok(ts::generate(&contract, &parameters)?)
}

#[test]
fn the_example_contract_generates_the_golden_python_stub() -> Result<(), Box<dyn Error>> {
    assert_golden_directory(&example_python_files()?, PYTHON_GOLDEN_DIRECTORY)
}

fn example_python_files() -> Result<Vec<GeneratedFile>, Box<dyn Error>> {
    let parameters: PythonStubParameters = PYTHON_PARAMETER.parse()?;
    let contract = Contract::of_request(&example_request_with(PYTHON_PARAMETER)?)?;
    Ok(python::generate(&contract, &parameters)?)
}

#[test]
fn the_contract_with_keys_in_oneofs_generates_the_golden_typescript_stub()
-> Result<(), Box<dyn Error>> {
    let parameters: TsStubParameters = TS_PARAMETER.parse()?;
    let mut compiler =
        protox::Compiler::new([crate_path("tests/fixtures"), crate_path("../../proto")])?;
    compiler
        .include_imports(true)
        .include_source_info(true)
        .open_file(KEYS_FILE)?;
    let request = Request::of(
        vec![KEYS_FILE.to_owned()],
        TS_PARAMETER.to_owned(),
        &compiler.encode_file_descriptor_set(),
    );
    let contract = Contract::of_request(&request)?;

    assert_golden_directory(
        &ts::generate(&contract, &parameters)?,
        KEYS_TS_GOLDEN_DIRECTORY,
    )
}
