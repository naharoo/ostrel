//! Compiles the internal records with the pure-Rust `protox` compiler. The gateway and options types the records
//! name are the ones `ostrel-gateway-proto` generates, so no second copy of them is written here.

use std::error::Error;
use std::path::PathBuf;

const PROTO_ROOT: &str = "../../proto";
const RECORDS: &str = "ostrel/internal/v1/records.proto";
const OPTIONS: &str = "ostrel/options.proto";
const GATEWAY_PACKAGE: &str = ".ostrel.gateway.v1";
const GATEWAY_MODULE: &str = "::ostrel_gateway_proto::ostrel::gateway::v1";
const OPTIONS_MODULE: &str = "::ostrel_gateway_proto::ostrel";

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed={PROTO_ROOT}");

    let mut compiler = protox::Compiler::new([PROTO_ROOT])?;
    compiler
        .include_imports(true)
        .include_source_info(true)
        .open_file(RECORDS)?;
    let descriptors = compiler.file_descriptor_set();

    let out_dir = PathBuf::from(std::env::var("OUT_DIR")?);
    std::fs::write(
        out_dir.join("ostrel.fds.bin"),
        compiler.encode_file_descriptor_set(),
    )?;

    let mut config = prost_build::Config::new();
    config.extern_path(GATEWAY_PACKAGE, GATEWAY_MODULE);
    let options = descriptors
        .file
        .iter()
        .find(|file| file.name() == OPTIONS)
        .ok_or("the options proto is not among the imports of the records")?;
    // The package `ostrel` also holds `ostrel.internal.v1`, so each top-level type of the options is named, not
    // the package.
    let mut names: Vec<&str> = Vec::new();
    for message in &options.message_type {
        names.push(message.name());
    }
    for enumeration in &options.enum_type {
        names.push(enumeration.name());
    }
    for name in names {
        config.extern_path(
            format!(".ostrel.{name}"),
            format!("{OPTIONS_MODULE}::{name}"),
        );
    }
    config.compile_fds(descriptors)?;
    Ok(())
}
