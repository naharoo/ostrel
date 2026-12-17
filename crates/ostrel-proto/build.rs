//! Compiles `proto/ostrel` with the pure-Rust `protox` compiler, so building needs no system `protoc`.

use std::error::Error;
use std::path::PathBuf;

const PROTO_ROOT: &str = "../../proto";
const PROTO_FILES: [&str; 3] = [
    "ostrel/options.proto",
    "ostrel/gateway/v1/gateway.proto",
    "ostrel/internal/v1/records.proto",
];

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed={PROTO_ROOT}");

    let mut compiler = protox::Compiler::new([PROTO_ROOT])?;
    compiler
        .include_imports(true)
        .include_source_info(true)
        .open_files(PROTO_FILES)?;

    let out_dir = PathBuf::from(std::env::var("OUT_DIR")?);
    std::fs::write(
        out_dir.join("ostrel.fds.bin"),
        compiler.encode_file_descriptor_set(),
    )?;

    tonic_prost_build::configure()
        .build_transport(false)
        .boxed(".ostrel.gateway.v1.Outcome.quota_limit")
        .compile_fds(compiler.file_descriptor_set())?;
    Ok(())
}
