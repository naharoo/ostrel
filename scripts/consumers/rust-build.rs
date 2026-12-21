// The build script of every Rust consumer. The harness writes it and the template cannot, so the stub of the
// consumer is always the one the installed `ostrel-codegen` writes from the contract of the run.
use std::error::Error;
use std::path::PathBuf;

use ostrel_codegen::parameters::MessagesPath;
use ostrel_codegen::service_generator::StubServiceGenerator;

const CONTRACT_DIRECTORY: &str = "contract";
const CONTRACT_FILE: &str = "consumer/words/v1/words.proto";

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed={CONTRACT_DIRECTORY}");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR")?);
    let mut compiler = protox::Compiler::new([CONTRACT_DIRECTORY])?;
    compiler
        .include_imports(true)
        .include_source_info(true)
        .open_file(CONTRACT_FILE)?;
    let stubs = StubServiceGenerator::new(
        compiler.encode_file_descriptor_set(),
        MessagesPath::this_module(),
    );
    prost_build::Config::new()
        .out_dir(out_dir)
        .service_generator(Box::new(stubs))
        .compile_fds(compiler.file_descriptor_set())?;
    Ok(())
}
