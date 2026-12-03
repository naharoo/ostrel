//! Fixtures shared by the CEL unit tests.

use std::sync::{Arc, OnceLock};

use cel::{Env, IdedExpr};
use prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor};
use protox::Compiler;
use protox::file::{ChainFileResolver, File, FileResolver, GoogleFileResolver};

use super::compiler::dialect_runtime;

const FIXTURE_PATH: &str = "ostrel/test/v1/fixture.proto";

const FIXTURE_PROTO: &str = r#"
syntax = "proto3";
package ostrel.test.v1;

import "google/protobuf/duration.proto";
import "google/protobuf/timestamp.proto";
import "google/protobuf/wrappers.proto";

enum Level {
  LEVEL_UNSPECIFIED = 0;
  LEVEL_HIGH = 2;
}

message Scalars {
  double f_double = 1;
  float f_float = 2;
  int32 f_int32 = 3;
  int64 f_int64 = 4;
  uint32 f_uint32 = 5;
  uint64 f_uint64 = 6;
  sint32 f_sint32 = 7;
  sint64 f_sint64 = 8;
  fixed32 f_fixed32 = 9;
  fixed64 f_fixed64 = 10;
  sfixed32 f_sfixed32 = 11;
  sfixed64 f_sfixed64 = 12;
  bool f_bool = 13;
  string f_string = 14;
  bytes f_bytes = 15;
  Level f_enum = 16;
}

message Order {
  string id = 1;
  Address address = 2;
  repeated Item items = 3;
  map<string, string> tags = 4;
  map<int32, Item> by_position = 5;
  optional string coupon = 6;
  oneof payment {
    string card = 7;
    string invoice = 8;
  }
  google.protobuf.Timestamp placed_at = 9;
  google.protobuf.Duration hold_for = 10;
  google.protobuf.StringValue note = 11;
  repeated string labels = 12;
  map<bool, string> by_flag = 13;
  map<int64, string> by_int64 = 14;
  map<uint32, string> by_uint32 = 15;
  map<uint64, string> by_uint64 = 16;
  repeated google.protobuf.Timestamp history = 17;
  map<string, google.protobuf.Timestamp> deadlines = 18;
}

message Address {
  string city = 1;
}

message Item {
  string sku = 1;
  int32 count = 2;
}
"#;

struct FixtureFile;

impl FileResolver for FixtureFile {
    fn open_file(&self, name: &str) -> Result<File, protox::Error> {
        if name == FIXTURE_PATH {
            File::from_source(name, FIXTURE_PROTO)
        } else {
            Err(protox::Error::file_not_found(name))
        }
    }
}

/// One pool for the whole run: descriptors of two compilations of the same source are not equal.
fn pool() -> &'static DescriptorPool {
    static POOL: OnceLock<DescriptorPool> = OnceLock::new();
    POOL.get_or_init(|| {
        let mut resolver = ChainFileResolver::new();
        resolver.add(FixtureFile);
        resolver.add(GoogleFileResolver::new());
        let mut compiler = Compiler::with_file_resolver(resolver);
        compiler.open_file(FIXTURE_PATH).unwrap();
        compiler.descriptor_pool()
    })
}

/// A message of the fixture or of the well-known types, by full name.
pub(crate) fn message(full_name: &str) -> MessageDescriptor {
    pool().get_message_by_name(full_name).unwrap()
}

pub(crate) fn order() -> MessageDescriptor {
    message("ostrel.test.v1.Order")
}

pub(crate) fn scalars() -> MessageDescriptor {
    message("ostrel.test.v1.Scalars")
}

pub(crate) fn empty(descriptor: MessageDescriptor) -> DynamicMessage {
    DynamicMessage::new(descriptor)
}

pub(crate) fn runtime() -> Arc<Env> {
    Arc::new(dialect_runtime())
}

/// The AST the dialect's parser produces for `source`.
pub(crate) fn parse(source: &str) -> IdedExpr {
    dialect_runtime()
        .compile(source)
        .unwrap()
        .expression()
        .clone()
}
