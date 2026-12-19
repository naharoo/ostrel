use std::fs;

use prost::Message as _;
use prost_build::{Comments, Service as ProstService};
use prost_types::{FileDescriptorSet, ServiceOptions};

use super::*;
use crate::contract::Contract;
use crate::request::Request;
use crate::rust;
use crate::test_support::{ORDERS_FILE, ORDERS_HEADER, descriptor_set_of, orders_descriptor_set};

const PACKAGE: &str = "acme.orders.v1";

const ORDERS: &str = r"
message CreateOrderRequest { string order_id = 1; }
message CreateOrderResponse {}
service Orders {
  rpc Create(CreateOrderRequest) returns (CreateOrderResponse);
}
";

const TYPES_FILE: &str = "acme/types/v1/types.proto";
const TYPES: &str = "syntax = \"proto3\";\npackage acme.types.v1;\nmessage Item {}\n";

fn generator_of(descriptor_set: Vec<u8>, messages: &str) -> StubServiceGenerator {
    StubServiceGenerator::new(descriptor_set, messages.parse().expect("a messages path"))
}

fn orders_generator(messages: &str) -> StubServiceGenerator {
    generator_of(orders_descriptor_set(ORDERS), messages)
}

fn appended(generator: &mut StubServiceGenerator, package: &str, buf: &str) -> String {
    let mut buf = buf.to_owned();
    generator.finalize_package(package, &mut buf);
    buf
}

/// What the plugin writes for the contract, with its `include!` of the descriptor set's file replaced by
/// that file's declaration: the stub a build script appends to the module of the package.
fn expected_stub(messages: &str) -> String {
    let request = Request::of(
        vec![ORDERS_FILE.to_owned()],
        format!("lang=rust,rust_messages_path={messages}"),
        &orders_descriptor_set(ORDERS),
    );
    let contract = Contract::of_request(&request).expect("the contract reads");
    let parameters = format!("lang=rust,rust_messages_path={messages}")
        .parse()
        .expect("the parameters parse");
    let files = rust::generate(&contract, &parameters).expect("the contract generates");
    let [stub, descriptor] = files.as_slice() else {
        panic!("the plugin writes a stub and a descriptor file");
    };
    let declaration: Vec<&str> = descriptor.content().lines().skip(3).collect();
    let mut lines: Vec<String> = Vec::new();
    for line in stub.content().lines() {
        if line.starts_with("// Include it in a module of its own") {
            continue;
        }
        if line.starts_with("include!(") {
            lines.extend(declaration.iter().map(|line| (*line).to_owned()));
        } else {
            lines.push(line.to_owned());
        }
    }
    lines.join("\n") + "\n"
}

#[test]
fn the_stub_of_a_package_is_appended_after_what_prost_wrote_for_its_messages() {
    let written = appended(&mut orders_generator("self"), PACKAGE, "// the messages\n");

    assert_eq!(
        written,
        format!("// the messages\n{}", expected_stub("self"))
    );
}

#[test]
fn the_stub_carries_its_descriptor_set_where_the_stub_of_a_file_includes_one() {
    let written = appended(&mut orders_generator("self"), PACKAGE, "");

    assert!(!written.contains("include!"), "{written}");
    assert_eq!(written.matches("pub const DESCRIPTOR_SET").count(), 1);
}

#[test]
fn the_messages_are_reached_through_the_path_the_generator_is_given() {
    let written = appended(&mut orders_generator("crate::pb"), PACKAGE, "");

    assert_eq!(written, expected_stub("crate::pb"));
    assert!(
        written.contains("crate::pb::CreateOrderRequest"),
        "{written}"
    );
}

#[test]
fn a_service_alone_is_given_nothing_because_the_stub_is_of_a_whole_contract() {
    let mut buf = String::new();

    orders_generator("self").generate(
        ProstService {
            name: "Orders".to_owned(),
            proto_name: "Orders".to_owned(),
            package: PACKAGE.to_owned(),
            comments: Comments::default(),
            methods: Vec::new(),
            options: ServiceOptions::default(),
        },
        &mut buf,
    );

    assert_eq!(buf, "");
}

#[test]
fn a_file_is_finalized_with_nothing_because_a_package_may_spread_over_files() {
    let mut buf = String::new();

    orders_generator("self").finalize(&mut buf);

    assert_eq!(buf, "");
}

#[test]
fn a_package_the_descriptor_set_has_no_file_of_is_a_compile_error() {
    let written = appended(&mut orders_generator("self"), "acme.nothing.v1", "");

    assert_eq!(
        written,
        "compile_error!(\"the descriptor set holds no file of the package `acme.nothing.v1`\");\n"
    );
}

#[test]
fn a_contract_the_stub_cannot_name_is_a_compile_error_with_the_refusal_of_the_plugin() {
    let mut generator = generator_of(
        orders_descriptor_set("message M {}\nservice Client {\n  rpc Create(M) returns (M);\n}\n"),
        "self",
    );

    let written = appended(&mut generator, PACKAGE, "");

    assert_eq!(
        written,
        "compile_error!(\"`acme.orders.v1.Client` generates the Rust item `Client`, which every \
         stub of this plugin already uses\");\n"
    );
}

#[test]
fn a_package_without_an_op_is_left_alone() {
    let mut generator = generator_of(
        descriptor_set_of(&[
            (ORDERS_FILE, &format!("{ORDERS_HEADER}{ORDERS}")),
            (TYPES_FILE, TYPES),
        ]),
        "self",
    );

    assert_eq!(
        appended(&mut generator, "acme.types.v1", "// kept\n"),
        "// kept\n"
    );
}

fn two_packages_in_one_build() -> Vec<u8> {
    descriptor_set_of(&[
        (ORDERS_FILE, &format!("{ORDERS_HEADER}{ORDERS}")),
        (TYPES_FILE, TYPES),
    ])
}

fn hash_declared_by(stub: &str) -> &str {
    let line = stub
        .lines()
        .find(|line| line.starts_with("pub const CONTENT_HASH: &str = "))
        .expect("the stub declares its content hash");
    line.trim_start_matches("pub const CONTENT_HASH: &str = \"")
        .trim_end_matches("\";")
}

#[test]
fn the_content_hash_of_a_stub_is_the_one_the_plugin_and_the_registry_know_when_the_build_compiles_other_packages_too()
 {
    let plugin_shaped = Request::of(
        vec![ORDERS_FILE.to_owned()],
        String::new(),
        &orders_descriptor_set(ORDERS),
    );
    let known = Contract::of_request(&plugin_shaped).expect("the contract reads");

    let written = appended(
        &mut generator_of(two_packages_in_one_build(), "self"),
        PACKAGE,
        "",
    );

    assert_eq!(
        hash_declared_by(&written),
        known.descriptor_set().content_hash().as_str()
    );
}

#[test]
fn a_stub_is_the_same_text_whether_or_not_the_build_compiles_other_packages() {
    let alone = appended(&mut orders_generator("self"), PACKAGE, "");

    let among_others = appended(
        &mut generator_of(two_packages_in_one_build(), "self"),
        PACKAGE,
        "",
    );

    assert_eq!(among_others, alone);
}

#[test]
fn a_message_named_like_an_item_of_the_stub_is_a_compile_error_where_the_messages_share_its_module() {
    let mut generator = generator_of(
        orders_descriptor_set("message Call {}\nmessage M {}\nservice Orders {\n  rpc Create(M) returns (M);\n}\n"),
        "self",
    );

    let written = appended(&mut generator, PACKAGE, "");

    assert_eq!(
        written,
        "compile_error!(\"`acme.orders.v1.Call` generates the Rust item `Call`, which every \
         stub of this plugin already uses\");\n"
    );
}

#[test]
fn a_descriptor_set_that_does_not_decode_is_a_compile_error() {
    let written = appended(&mut generator_of(vec![0xff, 0xff], "self"), PACKAGE, "");

    assert!(
        written.starts_with("compile_error!(\"the descriptor set does not link: "),
        "{written}"
    );
    assert!(written.ends_with("\");\n"), "{written}");
}

#[test]
fn prost_writes_the_messages_and_the_stub_of_a_package_into_one_module_file() {
    let directory = tempfile::tempdir().expect("a directory");
    let bytes = orders_descriptor_set(ORDERS);
    let descriptors = FileDescriptorSet::decode(bytes.as_slice()).expect("a descriptor set");

    prost_build::Config::new()
        .out_dir(directory.path())
        .service_generator(Box::new(generator_of(bytes, "self")))
        .compile_fds(descriptors)
        .expect("prost generates");

    let module = fs::read_to_string(directory.path().join(format!("{PACKAGE}.rs")))
        .expect("the module of the package");
    assert!(module.contains("pub struct CreateOrderRequest"), "{module}");
    assert!(module.contains("pub const DESCRIPTOR_SET"), "{module}");
    assert!(module.contains("CONTENT_HASH"), "{module}");
}
