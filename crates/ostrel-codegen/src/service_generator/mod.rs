//! The hook for a Rust project that generates its messages with `prost_build` in `build.rs`:
//! `Config::service_generator(Box::new(StubServiceGenerator::new(..)))` appends the Ostrel stub of each
//! package that declares an op to the module `prost` writes for the package.
//!
//! `prost_build::Service` carries no `(ostrel.op)` option, so the generator is configured with the
//! encoded descriptor set the build compiled, which keeps every option, and reads the contract from the
//! files of the package and what they import, as the plugin does: the stub embeds the set the registry
//! knows the contract by, whatever else the build compiles. A stub is of a whole contract, so it is written when the package is finalized and
//! never for a service alone. A contract the stub cannot be written for becomes a `compile_error!` in the
//! module, because a service generator cannot fail any other way.

use prost_build::{Service, ServiceGenerator};
use prost_reflect::DescriptorPool;

use crate::contract::{Contract, ContractError};
use crate::parameters::MessagesPath;
use crate::request::{self, Request};
use crate::rust;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StubServiceGenerator {
    descriptor_set: Vec<u8>,
    messages: MessagesPath,
}

impl StubServiceGenerator {
    /// A generator of the stubs of the contracts in `descriptor_set`, an encoded
    /// `google.protobuf.FileDescriptorSet` of every file the build compiles with its imports, whose
    /// messages the stub reaches through `messages` (`MessagesPath::this_module()` when `prost` writes
    /// them into the module the stub is appended to).
    pub fn new(descriptor_set: Vec<u8>, messages: MessagesPath) -> Self {
        Self {
            descriptor_set,
            messages,
        }
    }

    fn stub_of(&self, package: &str) -> Result<Option<String>, String> {
        let pool = DescriptorPool::decode(self.descriptor_set.as_slice())
            .map_err(|error| format!("the descriptor set does not link: {error}"))?;
        let files: Vec<String> = pool
            .files()
            .filter(|file| file.package_name() == package)
            .map(|file| file.name().to_owned())
            .collect();
        if files.is_empty() {
            return Err(format!(
                "the descriptor set holds no file of the package `{package}`"
            ));
        }
        let closure = request::closure_of(&pool, &self.descriptor_set, &files)
            .map_err(|error| format!("the descriptor set does not decode: {error}"))?;
        let request = Request::of(files, String::new(), &closure);
        let contract = match Contract::of_request(&request) {
            Ok(contract) => contract,
            Err(ContractError::NoOps { .. }) => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        rust::generate_inline(&contract, &self.messages)
            .map(Some)
            .map_err(|error| error.to_string())
    }
}

impl ServiceGenerator for StubServiceGenerator {
    fn generate(&mut self, _service: Service, _buf: &mut String) {}

    fn finalize_package(&mut self, package: &str, buf: &mut String) {
        match self.stub_of(package) {
            Ok(Some(stub)) => buf.push_str(&stub),
            Ok(None) => {}
            Err(reason) => {
                buf.push_str(&["compile_error!(", &format!("{reason:?}"), ");\n"].concat());
            }
        }
    }
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
