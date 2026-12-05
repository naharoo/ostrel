//! The binary invoked as `protoc-gen-ostrel`: one `CodeGeneratorRequest` in, one
//! `CodeGeneratorResponse` out, and nothing else on stdout ever.

use std::error::Error;
use std::io::Write as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ostrel::entry::PLUGIN_NAME;
use prost::Message as _;
use prost_types::FileDescriptorSet;
use prost_types::compiler::{CodeGeneratorRequest, CodeGeneratorResponse};

type Ok = Result<(), Box<dyn Error>>;

/// The binary cargo built for this test.
const OSTREL: &str = env!("CARGO_BIN_EXE_ostrel");

/// The file of the fixture contract, as `protoc` names it in `file_to_generate`.
const ORDERS_FILE: &str = "acme/orders/v1/orders.proto";

/// The parameter a `lang=rust` invocation carries.
const PARAMETER: &str = "lang=rust,rust_messages_path=crate::pb";

fn contracts() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/contracts")
}

fn proto_paths() -> Vec<PathBuf> {
    vec![
        contracts(),
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../proto"),
    ]
}

/// The bytes of the `CodeGeneratorRequest` `protoc` sends for the fixture contract.
fn request(parameter: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    let compiled =
        ostrel::contract::descriptor_set(&[contracts().join(ORDERS_FILE)], &proto_paths())?;
    let descriptor_set = FileDescriptorSet::decode(compiled.as_ref())?;
    Ok(CodeGeneratorRequest {
        file_to_generate: vec![ORDERS_FILE.to_owned()],
        parameter: Some(parameter.to_owned()),
        proto_file: descriptor_set.file,
        compiler_version: None,
    }
    .encode_to_vec())
}

/// What one invocation of the plugin left behind.
struct Answered {
    status: Option<i32>,
    out: Vec<u8>,
    err: String,
}

/// Runs the binary with `argv[0]` set to `program`, feeding `stdin` to it.
fn invoked(program: &str, stdin: &[u8]) -> Result<Answered, Box<dyn Error>> {
    let mut running = Command::new(OSTREL)
        .arg0(program)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    running
        .stdin
        .take()
        .ok_or("the child has no stdin")?
        .write_all(stdin)?;
    let ran = running.wait_with_output()?;
    Ok(Answered {
        status: ran.status.code(),
        out: ran.stdout,
        err: String::from_utf8(ran.stderr)?,
    })
}

#[test]
fn a_request_protoc_sends_is_answered_with_the_one_response_the_generator_makes_of_it() -> Ok {
    let requested = request(PARAMETER)?;

    let answered = invoked(PLUGIN_NAME, &requested)?;

    assert_eq!(answered.status, Some(0));
    assert_eq!(answered.err, "");
    assert_eq!(
        answered.out,
        ostrel_codegen::plugin::respond(&requested)?,
        "stdout carries the response's bytes and nothing else"
    );
    let response = CodeGeneratorResponse::decode(answered.out.as_slice())?;
    assert_eq!(response.error, None);
    assert!(
        !response.file.is_empty(),
        "the generator wrote the contract's stubs"
    );
    Ok(())
}

#[test]
fn a_request_that_does_not_decode_writes_nothing_and_fails() -> Ok {
    let answered = invoked(PLUGIN_NAME, b"\xff\xff\xff")?;

    assert_eq!(answered.status, Some(1));
    assert_eq!(
        answered.out,
        Vec::<u8>::new(),
        "nothing reaches stdout when there is no response to write"
    );
    assert_eq!(
        answered.err,
        "the plugin's stdin carries no CodeGeneratorRequest\n"
    );
    Ok(())
}

#[test]
fn a_parameter_the_generator_does_not_know_is_refused_in_the_response_and_exits_zero() -> Ok {
    let requested = request("lang=rust,rust_messages_path=crate::pb,nonsense=1")?;

    let answered = invoked(PLUGIN_NAME, &requested)?;

    assert_eq!(answered.status, Some(0));
    assert_eq!(answered.err, "");
    let response = CodeGeneratorResponse::decode(answered.out.as_slice())?;
    assert_eq!(
        response.error.as_deref(),
        Some("`nonsense` is no parameter of protoc-gen-ostrel")
    );
    assert_eq!(response.file, Vec::new(), "it wrote no stub");
    Ok(())
}

#[test]
fn a_plugin_invoked_through_the_path_it_is_installed_at_still_answers() -> Ok {
    let requested = request(PARAMETER)?;

    let answered = invoked(&format!("/usr/local/bin/{PLUGIN_NAME}"), &requested)?;

    assert_eq!(answered.status, Some(0));
    assert_eq!(answered.out, ostrel_codegen::plugin::respond(&requested)?);
    Ok(())
}

#[test]
fn the_binary_run_under_its_own_name_runs_its_subcommands() -> Ok {
    let ran = Command::new(OSTREL)
        .arg0("ostrel")
        .arg("version")
        .output()?;

    assert!(ran.status.success());
    let printed = String::from_utf8(ran.stdout)?;
    assert_eq!(printed.lines().count(), 1);
    let report: serde_json::Value = serde_json::from_str(printed.trim_end())?;
    assert_eq!(report["gateway_protocols"][0], "ostrel.gateway.v1");
    Ok(())
}

#[test]
fn a_name_that_merely_ends_in_the_plugin_s_name_is_not_the_plugin() -> Ok {
    let ran = Command::new(OSTREL)
        .arg0(format!("not-{PLUGIN_NAME}"))
        .arg("version")
        .output()?;

    assert!(
        ran.status.success(),
        "it ran its subcommand instead of the plugin"
    );
    assert!(String::from_utf8(ran.stdout)?.starts_with('{'));
    Ok(())
}
