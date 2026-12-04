use ostrel_proto::ostrel::{Dispatch, OpOptions};
use prost::Message as _;
use prost_reflect::{DescriptorPool, DynamicMessage, MethodDescriptor, ReflectMessage as _};

use super::*;
use crate::test_support::{ORDERS_FILE, encoded_request, orders_descriptor_set};

const BROADCAST_OP: &str = r"
message M {}
service Orders {
  rpc Create(M) returns (M) { option (ostrel.op) = { dispatch: BROADCAST }; }
}
";

fn op_options(descriptor_set: &[u8]) -> OpOptions {
    let pool = DescriptorPool::decode(descriptor_set).expect("the descriptor set decodes");
    let method: MethodDescriptor = pool
        .get_service_by_name("acme.orders.v1.Orders")
        .and_then(|service| service.methods().next())
        .expect("the contract declares the op");
    let extension = pool
        .get_extension_by_name("ostrel.op")
        .expect("the contract imports ostrel/options.proto");
    method
        .options()
        .get_extension(&extension)
        .as_message()
        .map(DynamicMessage::transcode_to)
        .transpose()
        .expect("the option is an OpOptions")
        .unwrap_or_default()
}

#[test]
fn a_decoded_request_keeps_the_ostrel_options_of_its_files() {
    let request = Request::decode(&encoded_request(BROADCAST_OP)).expect("the request decodes");

    assert_eq!(
        op_options(request.descriptor_set()).dispatch(),
        Dispatch::Broadcast
    );
}

#[test]
fn a_decoded_request_carries_the_files_to_generate_and_the_parameter() {
    let request = Request::decode(&encoded_request(BROADCAST_OP)).expect("the request decodes");

    assert_eq!(request.file_to_generate(), [ORDERS_FILE.to_owned()]);
    assert_eq!(
        request.parameter(),
        "lang=rust,rust_messages_path=crate::pb"
    );
}

#[test]
fn a_request_a_build_script_makes_carries_what_it_was_given() {
    let descriptor_set = orders_descriptor_set(BROADCAST_OP);

    let request = Request::of(
        vec![ORDERS_FILE.to_owned()],
        "lang=rust,rust_messages_path=crate::pb".to_owned(),
        &descriptor_set,
    );

    assert_eq!(request.file_to_generate(), [ORDERS_FILE.to_owned()]);
    assert_eq!(
        request.parameter(),
        "lang=rust,rust_messages_path=crate::pb"
    );
    assert_eq!(
        op_options(request.descriptor_set()).dispatch(),
        Dispatch::Broadcast
    );
}

#[test]
fn a_request_without_a_parameter_carries_none() {
    let mut encoded = DynamicMessage::decode(
        prost_types::compiler::CodeGeneratorRequest::default().descriptor(),
        encoded_request(BROADCAST_OP).as_slice(),
    )
    .expect("the request decodes");
    encoded.clear_field_by_name("parameter");

    let request = Request::decode(&encoded.encode_to_vec()).expect("the request decodes");

    assert_eq!(request.parameter(), "");
}

#[test]
fn a_request_that_does_not_decode_is_refused() {
    let error = Request::decode(b"\xff\xff\xff\xff").expect_err("the request does not decode");

    assert_eq!(
        error.to_string(),
        "the plugin's stdin carries no CodeGeneratorRequest"
    );
}

#[test]
fn a_request_without_files_carries_an_empty_descriptor_set() {
    let request = Request::of(Vec::new(), String::new(), &[]);

    assert_eq!(request.file_to_generate(), [] as [String; 0]);
    assert_eq!(request.descriptor_set(), []);
}
