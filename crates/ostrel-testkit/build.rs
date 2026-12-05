//! Generates the example contracts' message types with `prost-build` and their stubs with
//! `ostrel-codegen`, the way a gateway user generates both side by side, so the stubs of every op
//! shape are compiled against the sdk they call.

use std::error::Error;
use std::path::PathBuf;

use ostrel_codegen::contract::Contract;
use ostrel_codegen::parameters::RustStubParameters;
use ostrel_codegen::request::Request;

/// The example contracts live with the generator that writes the golden stub from the first, so the
/// compiled stubs and the reviewed stub always come from the same contract.
const CONTRACT_FILES: [&str; 2] = [
    "acme/orders/v1/orders.proto",
    "acme/billing/v1/billing.proto",
];
const CONTRACTS: &str = "../ostrel-codegen/contracts";
const OSTREL_PROTO: &str = "../../proto";
const MESSAGES_PATH: &str = "pb";

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed={CONTRACTS}");
    println!("cargo::rerun-if-changed={OSTREL_PROTO}");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR")?);
    for contract_file in CONTRACT_FILES {
        generate(&out_dir, contract_file)?;
    }
    Ok(())
}

fn generate(out_dir: &PathBuf, contract_file: &str) -> Result<(), Box<dyn Error>> {
    let mut compiler = protox::Compiler::new([CONTRACTS, OSTREL_PROTO])?;
    compiler
        .include_imports(true)
        .include_source_info(true)
        .open_file(contract_file)?;
    let descriptor_set = compiler.encode_file_descriptor_set();
    prost_build::Config::new()
        .out_dir(out_dir)
        .compile_fds(compiler.file_descriptor_set())?;

    let parameters: RustStubParameters =
        format!("lang=rust,rust_messages_path={MESSAGES_PATH}").parse()?;
    let request = Request::of(
        vec![contract_file.to_owned()],
        format!("lang=rust,rust_messages_path={MESSAGES_PATH}"),
        &descriptor_set,
    );
    for file in ostrel_codegen::rust::generate(&Contract::of_request(&request)?, &parameters)? {
        std::fs::write(out_dir.join(file.name()), file.content())?;
    }
    Ok(())
}
