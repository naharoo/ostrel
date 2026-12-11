use prost_reflect::DescriptorPool;
use protox::Compiler;
use protox::file::{
    ChainFileResolver, DescriptorSetFileResolver, File, FileResolver, GoogleFileResolver,
};

use super::*;
use crate::ostrel::{Delivery, Dispatch};

const ORDERS_FILE: &str = "acme/orders/v1/orders.proto";

const ORDERS_HEADER: &str = r#"
syntax = "proto3";
package acme.orders.v1;
import "ostrel/options.proto";
"#;

struct InlineFiles(Vec<(String, String)>);

impl FileResolver for InlineFiles {
    fn open_file(&self, name: &str) -> Result<File, protox::Error> {
        self.0
            .iter()
            .find(|(file_name, _)| file_name == name)
            .map_or_else(
                || Err(protox::Error::file_not_found(name)),
                |(_, source)| File::from_source(name, source),
            )
    }
}

fn pool_of(files: &[(&str, &str)]) -> DescriptorPool {
    let mut resolver = ChainFileResolver::new();
    resolver.add(InlineFiles(
        files
            .iter()
            .map(|(name, source)| ((*name).to_owned(), (*source).to_owned()))
            .collect(),
    ));
    resolver.add(
        DescriptorSetFileResolver::decode(FILE_DESCRIPTOR_SET)
            .expect("Ostrel's descriptor set decodes"),
    );
    resolver.add(GoogleFileResolver::new());
    let mut compiler = Compiler::with_file_resolver(resolver);
    compiler
        .open_files(files.iter().map(|(name, _)| *name))
        .expect("test sources compile");
    compiler.descriptor_pool()
}

fn orders_pool(body: &str) -> DescriptorPool {
    pool_of(&[(ORDERS_FILE, &format!("{ORDERS_HEADER}{body}"))])
}

const VENDORED_FILE: &str = "vendored/options.proto";

fn orders(pool: &DescriptorPool) -> ServiceDescriptor {
    pool.get_service_by_name("acme.orders.v1.Orders").unwrap()
}

fn create(pool: &DescriptorPool) -> MethodDescriptor {
    orders(pool)
        .methods()
        .find(|method| method.name() == "Create")
        .unwrap()
}

/// The error of decoding the string `abc` as a dynamic `ostrel.OpOptions` message.
fn undecodable_abc() -> DecodeError {
    let ostrel = DescriptorPool::decode(FILE_DESCRIPTOR_SET).unwrap();
    DynamicMessage::decode(
        ostrel.get_message_by_name("ostrel.OpOptions").unwrap(),
        b"abc".as_slice(),
    )
    .unwrap_err()
}

#[test]
fn options_without_ostrel_extensions_read_as_all_unset() {
    let pool = orders_pool("message M {}\nservice Orders { rpc Create(M) returns (M); }");

    assert_eq!(
        (
            read_service_defaults(&orders(&pool)),
            read_op_options(&create(&pool))
        ),
        (Ok(OpOptions::default()), Ok(OpOptions::default()))
    );
}

#[test]
fn reads_the_service_defaults_and_the_op_options() {
    let pool = orders_pool(
        r#"
message M {}
service Orders {
  option (ostrel.service_defaults) = { delivery: AT_LEAST_ONCE timeout: "30s" };
  rpc Create(M) returns (M) { option (ostrel.op) = { dispatch: BROADCAST }; }
}
"#,
    );

    assert_eq!(
        (
            read_service_defaults(&orders(&pool)),
            read_op_options(&create(&pool))
        ),
        (
            Ok(OpOptions {
                delivery: Delivery::AtLeastOnce.into(),
                timeout: Some("30s".to_owned()),
                ..OpOptions::default()
            }),
            Ok(OpOptions {
                dispatch: Dispatch::Broadcast.into(),
                ..OpOptions::default()
            })
        )
    );
}

#[test]
fn reads_options_by_field_number_whatever_the_contract_calls_the_extensions() {
    let pool = pool_of(&[
        (
            VENDORED_FILE,
            r#"
syntax = "proto3";
package vendored;
import "google/protobuf/descriptor.proto";
enum Dispatch { DISPATCH_UNSPECIFIED = 0; UNICAST = 1; BROADCAST = 2; }
message Op { Dispatch dispatch = 1; }
extend google.protobuf.MethodOptions { Op op = 50100; }
extend google.protobuf.ServiceOptions { Op defaults = 50101; }
"#,
        ),
        (
            ORDERS_FILE,
            r#"
syntax = "proto3";
package acme.orders.v1;
import "vendored/options.proto";
message M {}
service Orders {
  option (vendored.defaults) = { dispatch: UNICAST };
  rpc Create(M) returns (M) { option (vendored.op) = { dispatch: BROADCAST }; }
}
"#,
        ),
    ]);

    assert_eq!(
        (
            read_service_defaults(&orders(&pool)),
            read_op_options(&create(&pool))
        ),
        (
            Ok(OpOptions {
                dispatch: Dispatch::Unicast.into(),
                ..OpOptions::default()
            }),
            Ok(OpOptions {
                dispatch: Dispatch::Broadcast.into(),
                ..OpOptions::default()
            })
        )
    );
}

#[test]
fn a_value_that_is_not_op_options_under_ostrel_numbers_is_a_decode_error() {
    let pool = pool_of(&[
        (
            VENDORED_FILE,
            r#"
syntax = "proto3";
package vendored;
import "google/protobuf/descriptor.proto";
extend google.protobuf.MethodOptions { string op = 50100; }
extend google.protobuf.ServiceOptions { string defaults = 50101; }
"#,
        ),
        (
            ORDERS_FILE,
            r#"
syntax = "proto3";
package acme.orders.v1;
import "vendored/options.proto";
message M {}
service Orders {
  option (vendored.defaults) = "abc";
  rpc Create(M) returns (M) { option (vendored.op) = "abc"; }
}
"#,
        ),
    ]);

    assert_eq!(
        (
            read_service_defaults(&orders(&pool)),
            read_op_options(&create(&pool))
        ),
        (Err(undecodable_abc()), Err(undecodable_abc()))
    );
}

#[test]
fn options_holding_only_known_fields_have_no_unknown_fields() {
    let pool = orders_pool(
        r#"
message M {}
service Orders {
  option (ostrel.service_defaults) = { retry: { max_attempts: 2 } };
  rpc Create(M) returns (M) {
    option (ostrel.op) = { retry: { backoff: { initial: "1s" } } quotas: [{ name: "q" }] };
  }
}
"#,
    );

    assert_eq!(
        (
            unknown_service_default_fields(&orders(&pool)),
            unknown_op_option_fields(&create(&pool))
        ),
        (Ok(Vec::new()), Ok(Vec::new()))
    );
}

#[test]
fn options_without_ostrel_extensions_have_no_unknown_fields() {
    let pool = orders_pool("message M {}\nservice Orders { rpc Create(M) returns (M); }");

    assert_eq!(
        (
            unknown_service_default_fields(&orders(&pool)),
            unknown_op_option_fields(&create(&pool))
        ),
        (Ok(Vec::new()), Ok(Vec::new()))
    );
}

/// A contract whose copy of `options.proto` declares fields Ostrel's does not: field 99 of `OpOptions`, field 9 of
/// `Retry`, field 7 of `Backoff` and field 12 of `Quota`.
fn vendored_with_unknown_fields() -> DescriptorPool {
    pool_of(&[
        (
            VENDORED_FILE,
            r#"
syntax = "proto3";
package vendored;
import "google/protobuf/descriptor.proto";
message Backoff { optional string initial = 1; optional string extra = 7; }
message Retry { optional uint32 max_attempts = 1; Backoff backoff = 2; optional bool extra = 9; }
message Quota { string name = 1; optional string extra = 12; }
message Op { Retry retry = 7; repeated Quota quotas = 16; optional string extra = 99; }
extend google.protobuf.MethodOptions { Op op = 50100; }
extend google.protobuf.ServiceOptions { Op defaults = 50101; }
"#,
        ),
        (
            ORDERS_FILE,
            r#"
syntax = "proto3";
package acme.orders.v1;
import "vendored/options.proto";
message M {}
service Orders {
  option (vendored.defaults) = { extra: "x" };
  rpc Create(M) returns (M) {
    option (vendored.op) = {
      extra: "x"
      retry: { max_attempts: 2 extra: true backoff: { initial: "1s" extra: "x" } }
      quotas: [{ name: "a" }, { name: "b" extra: "x" }]
    };
  }
}
"#,
        ),
    ])
}

#[test]
fn lists_unknown_fields_by_their_option_path_and_number() {
    let pool = vendored_with_unknown_fields();

    assert_eq!(
        (
            unknown_service_default_fields(&orders(&pool)),
            unknown_op_option_fields(&create(&pool))
        ),
        (
            Ok(vec!["99".to_owned()]),
            Ok(vec![
                "99".to_owned(),
                "retry.9".to_owned(),
                "retry.backoff.7".to_owned(),
                "quotas.12".to_owned(),
            ])
        )
    );
}

#[test]
fn unknown_fields_of_options_that_do_not_decode_are_the_decode_error() {
    let pool = pool_of(&[
        (
            VENDORED_FILE,
            r#"
syntax = "proto3";
package vendored;
import "google/protobuf/descriptor.proto";
extend google.protobuf.MethodOptions { string op = 50100; }
extend google.protobuf.ServiceOptions { string defaults = 50101; }
"#,
        ),
        (
            ORDERS_FILE,
            r#"
syntax = "proto3";
package acme.orders.v1;
import "vendored/options.proto";
message M {}
service Orders {
  option (vendored.defaults) = "abc";
  rpc Create(M) returns (M) { option (vendored.op) = "abc"; }
}
"#,
        ),
    ]);

    assert_eq!(
        (
            unknown_service_default_fields(&orders(&pool)),
            unknown_op_option_fields(&create(&pool))
        ),
        (Err(undecodable_abc()), Err(undecodable_abc()))
    );
}

fn deprecation_of_create(body: &str) -> bool {
    is_deprecated(&create(&orders_pool(body)))
}

#[test]
fn an_rpc_marked_deprecated_is_deprecated() {
    assert!(deprecation_of_create(
        "message M {}\nservice Orders { rpc Create(M) returns (M) { option deprecated = true; } }"
    ));
}

#[test]
fn an_rpc_of_a_deprecated_service_is_deprecated() {
    assert!(deprecation_of_create(
        "message M {}\nservice Orders { option deprecated = true; rpc Create(M) returns (M); }"
    ));
}

#[test]
fn an_rpc_neither_it_nor_its_service_deprecates_is_not_deprecated() {
    assert!(!deprecation_of_create(
        "message M {}\nservice Orders { rpc Create(M) returns (M); }"
    ));
    assert!(!deprecation_of_create(
        "message M {}\nservice Orders { option deprecated = false; rpc Create(M) returns (M) { option deprecated = false; } }"
    ));
}
