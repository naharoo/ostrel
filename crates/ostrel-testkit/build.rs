//! Generates the example contracts' message types with `prost-build` and their stubs with
//! `ostrel-codegen`, the way a gateway user generates both side by side, so the stubs of every op
//! shape are compiled against the sdk they call.

use std::error::Error;
use std::path::PathBuf;

use ostrel_codegen::contract::Contract;
use ostrel_codegen::parameters::RustStubParameters;
use ostrel_codegen::request::Request;
use ostrel_proto::canonical_descriptor_set::canonicalize;

/// The example contracts live with the generator that writes the golden stub from the first, so the
/// compiled stubs and the reviewed stub always come from the same contract.
const CONTRACT_FILES: [&str; 4] = [
    "acme/orders/v1/orders.proto",
    "acme/billing/v1/billing.proto",
    "acme/shipping/v1/shipping.proto",
    "acme/passport/v1/passport.proto",
];
const BROADCAST_FILE: &str = "acme/broadcast/v1/broadcast.proto";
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
    describe_messages_only(&out_dir, BROADCAST_FILE)?;
    Ok(())
}

/// A contract the generator refuses (a Broadcast op) is compiled for its messages and its canonical descriptor
/// set, and its stub is not generated.
fn describe_messages_only(out_dir: &PathBuf, contract_file: &str) -> Result<(), Box<dyn Error>> {
    let mut compiler = protox::Compiler::new([CONTRACTS, OSTREL_PROTO])?;
    compiler
        .include_imports(true)
        .include_source_info(true)
        .open_file(contract_file)?;
    prost_build::Config::new()
        .out_dir(out_dir)
        .compile_fds(compiler.file_descriptor_set())?;
    let canonical = canonicalize(&compiler.encode_file_descriptor_set())?;
    std::fs::write(
        out_dir.join("acme.broadcast.v1.descriptor"),
        canonical.as_bytes(),
    )?;
    std::fs::write(
        out_dir.join("acme.broadcast.v1.hash"),
        canonical.content_hash().as_str(),
    )?;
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

    let parameter = format!("lang=rust,rust_messages_path={MESSAGES_PATH}");
    let parameters: RustStubParameters = parameter.parse()?;
    let request = Request::of(vec![contract_file.to_owned()], parameter, &descriptor_set);
    for file in ostrel_codegen::rust::generate(&Contract::of_request(&request)?, &parameters)? {
        std::fs::write(out_dir.join(file.name()), file.content())?;
    }
    Ok(())
}
