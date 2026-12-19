use std::io::{self, Read, Write};

use prost_types::compiler::CodeGeneratorResponse;
use prost_types::compiler::code_generator_response::Feature;
use prost_types::compiler::code_generator_response::File;

use super::*;
use crate::test_support::{
    ORDERS_FILE, PARAMETER, encoded_request, encoded_request_of, orders_descriptor_set,
};

const ONE_OP: &str = r"
message M {}
service Orders {
  rpc Create(M) returns (M);
}
";

fn response_to(request: &[u8]) -> CodeGeneratorResponse {
    let written = respond(request).expect("the request decodes");
    CodeGeneratorResponse::decode(written.as_slice()).expect("the answer is a response")
}

fn request_with(parameter: &str) -> Vec<u8> {
    encoded_request_of(&[ORDERS_FILE], parameter, &orders_descriptor_set(ONE_OP))
}

#[test]
fn a_request_is_answered_with_the_files_of_its_contract() {
    let response = response_to(&encoded_request(ONE_OP));

    assert_eq!(response.error, None);
    let names: Vec<&str> = response.file.iter().map(File::name).collect();
    assert_eq!(
        names,
        [
            "acme.orders.v1.ostrel.rs",
            "acme.orders.v1.ostrel.descriptor.rs"
        ]
    );
    assert!(
        response.file[0]
            .content()
            .contains("pub struct OrdersClient {"),
        "{}",
        response.file[0].content()
    );
}

#[test]
fn the_plugin_tells_protoc_it_reads_proto3_optional() {
    let response = response_to(&encoded_request(ONE_OP));

    assert_eq!(
        response.supported_features,
        Some(Feature::Proto3Optional as u64)
    );
}

#[test]
fn the_answer_is_one_response_and_nothing_else() {
    let answer = respond(&encoded_request(ONE_OP)).expect("the request decodes");

    let response =
        CodeGeneratorResponse::decode(answer.as_slice()).expect("the answer is one response");
    assert_eq!(response.encode_to_vec(), answer);
}

#[test]
fn a_parameter_the_plugin_does_not_know_is_reported_in_the_response() {
    let response = response_to(&request_with(
        "lang=rust,rust_messages_path=crate::pb,verbose=1",
    ));

    assert_eq!(
        response.error,
        Some("`verbose` is no parameter of protoc-gen-ostrel".to_owned())
    );
    assert_eq!(response.file, []);
    assert_eq!(
        response.supported_features,
        Some(Feature::Proto3Optional as u64)
    );
}

#[test]
fn a_contract_the_plugin_cannot_read_is_reported_in_the_response() {
    let response = response_to(&encoded_request_of(
        &[],
        PARAMETER,
        &orders_descriptor_set(ONE_OP),
    ));

    assert_eq!(
        response.error,
        Some("the request names no file to generate".to_owned())
    );
    assert_eq!(response.file, []);
}

#[test]
fn a_contract_the_plugin_cannot_write_in_rust_is_reported_in_the_response() {
    let response = response_to(&encoded_request(
        r"
message M {}
service Orders {
  rpc Create(M) returns (M);
  rpc CREATE(M) returns (M);
}
",
    ));

    assert_eq!(
        response.error,
        Some(
            "`acme.orders.v1.Orders/Create` and `acme.orders.v1.Orders/CREATE` both generate the \
             Rust item `OrdersCreateCall`"
                .to_owned()
        )
    );
    assert_eq!(response.file, []);
}

#[test]
fn a_java_request_is_answered_with_the_java_files_of_its_contract() {
    let response = response_to(&request_with("lang=java,java_package=io.acme.orders"));

    assert_eq!(response.error, None);
    let names: Vec<&str> = response.file.iter().map(File::name).collect();
    assert_eq!(
        names,
        [
            "io/acme/orders/Orders.java",
            "io/acme/orders/AcmeOrdersV1Descriptor.java"
        ]
    );
    assert!(
        response.file[0]
            .content()
            .contains("public final class Orders {"),
        "{}",
        response.file[0].content()
    );
}

#[test]
fn a_java_request_that_names_no_package_is_reported_in_the_response() {
    let response = response_to(&request_with("lang=java"));

    assert_eq!(
        response.error,
        Some(
            "the file `acme/orders/v1/orders.proto` sets no `java_package` option, so the parameter \
             `java_package` is required"
                .to_owned()
        )
    );
    assert_eq!(response.file, []);
}

#[test]
fn a_contract_the_plugin_cannot_write_in_java_is_reported_in_the_response() {
    let response = response_to(&encoded_request_of(
        &[ORDERS_FILE],
        "lang=java,java_package=io.acme.orders",
        &orders_descriptor_set(
            r"
message M {}
service Orders {
  rpc Default(M) returns (M);
}
",
        ),
    ));

    assert_eq!(
        response.error,
        Some(
            "`acme.orders.v1.Orders/Default` generates the Java identifier `default`, which is a \
             keyword of Java"
                .to_owned()
        )
    );
    assert_eq!(response.file, []);
}

#[test]
fn a_typescript_request_is_answered_with_the_module_of_its_contract() {
    let response = response_to(&request_with("lang=ts"));

    assert_eq!(response.error, None);
    let names: Vec<&str> = response.file.iter().map(File::name).collect();
    assert_eq!(names, ["acme/orders/v1/orders_ostrel.ts"]);
    assert!(
        response.file[0]
            .content()
            .contains("export class OrdersClient {"),
        "{}",
        response.file[0].content()
    );
}

#[test]
fn a_typescript_request_with_an_import_extension_that_is_none_is_refused_in_the_response() {
    let response = response_to(&request_with("lang=ts,ts_import_extension=.mjs"));

    assert_eq!(
        response.error,
        Some("the parameter `ts_import_extension` is `.mjs`; expected `.js` or `none`".to_owned())
    );
    assert_eq!(response.file, []);
}

#[test]
fn a_contract_the_plugin_cannot_write_in_typescript_is_reported_in_the_response() {
    let response = response_to(&encoded_request_of(
        &[ORDERS_FILE],
        "lang=ts",
        &orders_descriptor_set(
            r"
message M {}
service Orders {
  rpc Then(M) returns (M);
}
",
        ),
    ));

    assert_eq!(
        response.error,
        Some(
            "`acme.orders.v1.Orders/Then` generates the TypeScript item `then`, which every stub \
             of this plugin already uses"
                .to_owned()
        )
    );
    assert_eq!(response.file, []);
}

#[test]
fn a_python_request_is_answered_with_the_module_of_its_contract() {
    let response = response_to(&request_with("lang=python"));

    assert_eq!(response.error, None);
    let names: Vec<&str> = response.file.iter().map(File::name).collect();
    assert_eq!(names, ["acme/orders/v1/orders_ostrel.py"]);
    assert!(
        response.file[0]
            .content()
            .contains("class OrdersClient:"),
        "{}",
        response.file[0].content()
    );
}

#[test]
fn a_python_package_that_is_no_package_is_refused_in_the_response() {
    let response = response_to(&request_with("lang=python,python_package=gen.class"));

    assert_eq!(
        response.error,
        Some(
            "the parameter `python_package` is a Python package: its segment `class` is a Python keyword"
                .to_owned()
        )
    );
    assert_eq!(response.file, []);
}

#[test]
fn a_contract_the_plugin_cannot_write_in_python_is_reported_in_the_response() {
    let response = response_to(&encoded_request_of(
        &[ORDERS_FILE],
        "lang=python",
        &orders_descriptor_set(
            r"
message M {}
service Orders {
  rpc Import(M) returns (M);
}
",
        ),
    ));

    assert_eq!(
        response.error,
        Some(
            "`acme.orders.v1.Orders/Import` generates the Python identifier `import`, which is a \
             keyword of Python"
                .to_owned()
        )
    );
    assert_eq!(response.file, []);
}

#[test]
fn a_request_that_does_not_decode_is_no_response_at_all() {
    let error = respond(b"\xff\xff\xff\xff").expect_err("the request does not decode");

    assert_eq!(
        error.to_string(),
        "the plugin's stdin carries no CodeGeneratorRequest"
    );
}

#[test]
fn running_the_plugin_writes_the_response_and_nothing_else() {
    let request = encoded_request(ONE_OP);
    let mut written = Vec::new();

    run(&mut request.as_slice(), &mut written).expect("the plugin runs");

    assert_eq!(written, respond(&request).expect("the request decodes"));
}

#[test]
fn running_the_plugin_on_an_undecodable_request_writes_nothing() {
    let mut written = Vec::new();

    let error = run(&mut b"\xff\xff\xff\xff".as_slice(), &mut written)
        .expect_err("the request does not decode");

    assert_eq!(written, [] as [u8; 0]);
    assert_eq!(
        error.to_string(),
        "the plugin's stdin carries no CodeGeneratorRequest"
    );
}

#[test]
fn a_request_that_cannot_be_read_is_reported() {
    struct Unreadable;

    impl Read for Unreadable {
        fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("stdin is gone"))
        }
    }

    let mut written = Vec::new();

    let error = run(&mut Unreadable, &mut written).expect_err("the request cannot be read");

    assert_eq!(written, [] as [u8; 0]);
    assert_eq!(error.to_string(), "the plugin could not read its request");
}

/// The step of the plugin's writing that fails, so one double covers both ways it can.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Failing {
    Write,
    Flush,
}

struct FailingWriter {
    failing: Failing,
    written: Vec<u8>,
}

impl FailingWriter {
    fn failure(&self, step: Failing) -> io::Result<()> {
        if self.failing == step {
            return Err(io::Error::other("stdout is gone"));
        }
        Ok(())
    }
}

impl Write for FailingWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.failure(Failing::Write)?;
        self.written.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.failure(Failing::Flush)
    }
}

#[test]
fn a_response_that_cannot_be_written_is_reported() {
    let request = encoded_request(ONE_OP);
    let mut written = FailingWriter {
        failing: Failing::Write,
        written: Vec::new(),
    };

    let error =
        run(&mut request.as_slice(), &mut written).expect_err("the response cannot be written");

    assert_eq!(error.to_string(), "the plugin could not write its response");
    assert_eq!(written.written, [] as [u8; 0]);
}

#[test]
fn a_response_that_cannot_be_flushed_is_reported() {
    let request = encoded_request(ONE_OP);
    let mut written = FailingWriter {
        failing: Failing::Flush,
        written: Vec::new(),
    };

    let error =
        run(&mut request.as_slice(), &mut written).expect_err("the response cannot be flushed");

    assert_eq!(error.to_string(), "the plugin could not write its response");
    assert_eq!(
        written.written,
        respond(&request).expect("the request decodes")
    );
}
