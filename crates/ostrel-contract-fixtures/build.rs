//! Generates the example contracts' message types with `prost-build` and their stubs with
//! `ostrel-codegen`, the way a gateway user generates both side by side, so the stubs of every op
//! shape are compiled against the sdk they call.

use std::error::Error;
use std::path::{Path, PathBuf};

use ostrel_codegen::contract::Contract;
use ostrel_codegen::parameters::{MessagesPath, RustStubParameters};
use ostrel_codegen::request::Request;
use ostrel_codegen::service_generator::StubServiceGenerator;
use ostrel_gateway_proto::canonical_descriptor_set::canonicalize;

/// The example contracts live with the generator that writes the golden stub from the first, so the
/// compiled stubs and the reviewed stub always come from the same contract.
const CONTRACT_FILES: [&str; 4] = [
    "acme/orders/v1/orders.proto",
    "acme/billing/v1/billing.proto",
    "acme/shipping/v1/shipping.proto",
    "acme/passport/v1/passport.proto",
];
const BROADCAST_FILE: &str = "acme/broadcast/v1/broadcast.proto";
const FORMS_FILE: &str = "acme/forms/v1/forms.proto";
const CONTRACTS: &str = "../../proto/examples";
/// The next revision of the contracts that have one, under the same file names.
const NEXT_REVISIONS: &str = "../../proto/examples-next";
const OSTREL_PROTO: &str = "../../proto";
const MESSAGES_PATH: &str = "pb";
/// The contract whose stub is appended to the module of its messages by the `prost_build` hook, so that the
/// text the hook writes is compiled against the sdk.
const HOOKED_FILE: &str = "acme/billing/v1/billing.proto";

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed={CONTRACTS}");
    println!("cargo::rerun-if-changed={NEXT_REVISIONS}");
    println!("cargo::rerun-if-changed={OSTREL_PROTO}");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR")?);
    for contract_file in CONTRACT_FILES {
        if contract_file == HOOKED_FILE {
            generate_with_hook(&out_dir, contract_file)?;
        } else {
            generate(&out_dir, contract_file)?;
        }
    }
    describe_messages_only(&out_dir, BROADCAST_FILE, "acme.broadcast.v1")?;
    describe_messages_only(&out_dir, FORMS_FILE, "acme.forms.v1")?;
    describe_next_revision(&out_dir, FORMS_FILE, "acme.forms.v1")?;
    Ok(())
}

/// A contract that is compiled for its messages and its canonical descriptor set only, its stub not generated.
fn describe_messages_only(
    out_dir: &PathBuf,
    contract_file: &str,
    package: &str,
) -> Result<(), Box<dyn Error>> {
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
        out_dir.join(format!("{package}.descriptor")),
        canonical.as_bytes(),
    )?;
    std::fs::write(
        out_dir.join(format!("{package}.hash")),
        canonical.content_hash().as_str(),
    )?;
    Ok(())
}

/// The canonical descriptor set of the next revision of a contract: no message types, which the revision it
/// follows already generated under the same names.
fn describe_next_revision(
    out_dir: &Path,
    contract_file: &str,
    package: &str,
) -> Result<(), Box<dyn Error>> {
    let mut compiler = protox::Compiler::new([NEXT_REVISIONS, OSTREL_PROTO])?;
    compiler
        .include_imports(true)
        .include_source_info(true)
        .open_file(contract_file)?;
    let canonical = canonicalize(&compiler.encode_file_descriptor_set())?;
    std::fs::write(
        out_dir.join(format!("{package}.next.descriptor")),
        canonical.as_bytes(),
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

/// The stub the way a project that generates its messages in `build.rs` gets it: appended by `prost-build` to
/// the module of the package.
fn generate_with_hook(out_dir: &PathBuf, contract_file: &str) -> Result<(), Box<dyn Error>> {
    let mut compiler = protox::Compiler::new([CONTRACTS, OSTREL_PROTO])?;
    compiler
        .include_imports(true)
        .include_source_info(true)
        .open_file(contract_file)?;
    let hook = StubServiceGenerator::new(
        compiler.encode_file_descriptor_set(),
        MessagesPath::this_module(),
    );
    prost_build::Config::new()
        .out_dir(out_dir)
        .service_generator(Box::new(hook))
        .compile_fds(compiler.file_descriptor_set())?;
    Ok(())
}
