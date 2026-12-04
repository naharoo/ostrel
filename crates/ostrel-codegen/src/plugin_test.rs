use std::io::{self, Read, Write};

use prost::Message as _;
use prost_types::compiler::code_generator_response::Feature;
use prost_types::compiler::{CodeGeneratorRequest, CodeGeneratorResponse};

use super::*;
use crate::test_support::orders_request;

const ONE_OP: &str = r"
message M {}
service Orders {
  rpc Create(M) returns (M);
}
";

fn response_to(request: &CodeGeneratorRequest) -> CodeGeneratorResponse {
    let written = respond(&request.encode_to_vec()).expect("the request decodes");
    CodeGeneratorResponse::decode(written.as_slice()).expect("the answer is a response")
}

fn request_with(parameter: &str) -> CodeGeneratorRequest {
    let mut request = orders_request(ONE_OP);
    request.parameter = Some(parameter.to_owned());
    request
}

#[test]
fn a_request_is_answered_with_the_files_of_its_contract() {
    let response = response_to(&orders_request(ONE_OP));

    assert_eq!(response.error, None);
    let names: Vec<&str> = response.file.iter().map(|file| file.name()).collect();
    assert_eq!(names, ["acme.orders.v1.ostrel.rs"]);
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
    let response = response_to(&orders_request(ONE_OP));

    assert_eq!(
        response.supported_features,
        Some(Feature::Proto3Optional as u64)
    );
}

#[test]
fn the_answer_is_one_response_and_nothing_else() {
    let answer = respond(&orders_request(ONE_OP).encode_to_vec()).expect("the request decodes");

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
    let mut request = orders_request(ONE_OP);
    request.file_to_generate.clear();

    let response = response_to(&request);

    assert_eq!(
        response.error,
        Some("the request names no file to generate".to_owned())
    );
    assert_eq!(response.file, []);
}

#[test]
fn a_contract_the_plugin_cannot_write_in_rust_is_reported_in_the_response() {
    let request = orders_request(
        r"
message M {}
service Orders {
  rpc Create(M) returns (M);
  rpc CREATE(M) returns (M);
}
",
    );

    let response = response_to(&request);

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
fn a_request_that_does_not_decode_is_no_response_at_all() {
    let error = respond(b"\xff\xff\xff\xff").expect_err("the request does not decode");

    assert_eq!(
        error.to_string(),
        "the plugin's stdin carries no CodeGeneratorRequest"
    );
}

#[test]
fn running_the_plugin_writes_the_response_and_nothing_else() {
    let request = orders_request(ONE_OP).encode_to_vec();
    let mut written = Vec::new();

    run(&mut request.as_slice(), &mut written).expect("the plugin runs");

    assert_eq!(written, respond(&request).expect("the request decodes"));
}

#[test]
fn running_the_plugin_on_an_undecodable_request_writes_nothing() {
    let mut written = Vec::new();

    let error = run(&mut b"\xff\xff\xff\xff".as_slice(), &mut written)
        .expect_err("the request does not decode");

    assert_eq!(written, []);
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

    assert_eq!(written, []);
    assert_eq!(error.to_string(), "the plugin could not read its request");
}

#[test]
fn a_response_that_cannot_be_written_is_reported() {
    struct Unwritable;

    impl Write for Unwritable {
        fn write(&mut self, _bytes: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("stdout is gone"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let request = orders_request(ONE_OP).encode_to_vec();

    let error =
        run(&mut request.as_slice(), &mut Unwritable).expect_err("the response cannot be written");

    assert_eq!(error.to_string(), "the plugin could not write its response");
}
