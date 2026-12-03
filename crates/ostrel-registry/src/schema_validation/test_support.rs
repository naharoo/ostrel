//! Messages with `buf.validate` rules for the schema validation tests, compiled against a trimmed copy of
//! protovalidate's `buf/validate/validate.proto` that keeps its names and numbers.

use prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor, Value};

use super::PayloadSchema;
use crate::contract_descriptor::test_support::{ORDERS_FILE, pool_of};

pub(crate) const VALIDATE_FILE: &str = "buf/validate/validate.proto";

pub(crate) const VALIDATE_PROTO: &str = r#"
syntax = "proto2";
package buf.validate;
import "google/protobuf/descriptor.proto";

extend google.protobuf.MessageOptions { optional MessageRules message = 1159; }
extend google.protobuf.OneofOptions { optional OneofRules oneof = 1159; }
extend google.protobuf.FieldOptions { optional FieldRules field = 1159; }

message Rule {
  optional string id = 1;
  optional string message = 2;
  optional string expression = 3;
}
message MessageRules {
  repeated Rule cel = 3;
}
message OneofRules {
  optional bool required = 1;
}
enum Ignore {
  IGNORE_UNSPECIFIED = 0;
  IGNORE_IF_ZERO_VALUE = 1;
  IGNORE_ALWAYS = 3;
}
message FieldRules {
  repeated Rule cel = 23;
  optional bool required = 25;
  optional Ignore ignore = 27;
  oneof type {
    FloatRules float = 1;
    DoubleRules double = 2;
    Int32Rules int32 = 3;
    Int64Rules int64 = 4;
    UInt32Rules uint32 = 5;
    UInt64Rules uint64 = 6;
    SInt32Rules sint32 = 7;
    SInt64Rules sint64 = 8;
    Fixed32Rules fixed32 = 9;
    Fixed64Rules fixed64 = 10;
    SFixed32Rules sfixed32 = 11;
    SFixed64Rules sfixed64 = 12;
    BoolRules bool = 13;
    StringRules string = 14;
    BytesRules bytes = 15;
    EnumRules enum = 16;
    RepeatedRules repeated = 18;
    MapRules map = 19;
  }
}
message FloatRules {
  optional float const = 1;
  oneof less_than { float lt = 2; float lte = 3; }
  oneof greater_than { float gt = 4; float gte = 5; }
  repeated float in = 6;
  optional bool finite = 8;
}
message DoubleRules {
  optional double const = 1;
  oneof less_than { double lt = 2; double lte = 3; }
  oneof greater_than { double gt = 4; double gte = 5; }
  repeated double in = 6;
  optional bool finite = 8;
}
message Int32Rules {
  optional int32 const = 1;
  oneof less_than { int32 lt = 2; int32 lte = 3; }
  oneof greater_than { int32 gt = 4; int32 gte = 5; }
  repeated int32 in = 6;
  repeated int32 not_in = 7;
}
message Int64Rules {
  optional int64 const = 1;
  oneof less_than { int64 lt = 2; int64 lte = 3; }
  oneof greater_than { int64 gt = 4; int64 gte = 5; }
}
message UInt32Rules {
  optional uint32 const = 1;
  oneof less_than { uint32 lt = 2; uint32 lte = 3; }
  oneof greater_than { uint32 gt = 4; uint32 gte = 5; }
}
message UInt64Rules {
  optional uint64 const = 1;
  oneof less_than { uint64 lt = 2; uint64 lte = 3; }
  oneof greater_than { uint64 gt = 4; uint64 gte = 5; }
}
message SInt32Rules {
  optional sint32 const = 1;
  oneof less_than { sint32 lt = 2; sint32 lte = 3; }
  oneof greater_than { sint32 gt = 4; sint32 gte = 5; }
}
message SInt64Rules {
  optional sint64 const = 1;
  oneof less_than { sint64 lt = 2; sint64 lte = 3; }
  oneof greater_than { sint64 gt = 4; sint64 gte = 5; }
}
message Fixed32Rules {
  optional fixed32 const = 1;
  oneof less_than { fixed32 lt = 2; fixed32 lte = 3; }
  oneof greater_than { fixed32 gt = 4; fixed32 gte = 5; }
}
message Fixed64Rules {
  optional fixed64 const = 1;
  oneof less_than { fixed64 lt = 2; fixed64 lte = 3; }
  oneof greater_than { fixed64 gt = 4; fixed64 gte = 5; }
}
message SFixed32Rules {
  optional sfixed32 const = 1;
  oneof less_than { sfixed32 lt = 2; sfixed32 lte = 3; }
  oneof greater_than { sfixed32 gt = 4; sfixed32 gte = 5; }
}
message SFixed64Rules {
  optional sfixed64 const = 1;
  oneof less_than { sfixed64 lt = 2; sfixed64 lte = 3; }
  oneof greater_than { sfixed64 gt = 4; sfixed64 gte = 5; }
}
message BoolRules {
  optional bool const = 1;
}
message StringRules {
  optional string const = 1;
  optional uint64 min_len = 2;
  optional uint64 max_len = 3;
  optional string pattern = 6;
  optional string prefix = 7;
  repeated string in = 10;
  repeated string not_in = 11;
  oneof well_known { bool email = 12; }
}
message BytesRules {
  optional bytes const = 1;
  optional uint64 min_len = 2;
  optional uint64 max_len = 3;
}
message EnumRules {
  optional int32 const = 1;
  optional bool defined_only = 2;
}
message RepeatedRules {
  optional uint64 min_items = 1;
  optional uint64 max_items = 2;
  optional bool unique = 3;
  optional FieldRules items = 4;
}
message MapRules {
  optional uint64 min_pairs = 1;
}
"#;

/// A pool of package `acme.orders.v1` with `body` after a header importing `buf/validate/validate.proto`.
pub(crate) fn validated_pool(body: &str) -> DescriptorPool {
    let source = format!(
        "syntax = \"proto3\";\npackage acme.orders.v1;\nimport \"{VALIDATE_FILE}\";\n{body}"
    );
    pool_of(&[(VALIDATE_FILE, VALIDATE_PROTO), (ORDERS_FILE, &source)])
}

/// Message `acme.orders.v1.<name>` of `pool`.
pub(crate) fn message(pool: &DescriptorPool, name: &str) -> MessageDescriptor {
    pool.get_message_by_name(&format!("acme.orders.v1.{name}"))
        .unwrap_or_else(|| panic!("test contract has message {name}"))
}

/// The schema of message `name` of the contract `body`, which must build.
pub(crate) fn schema(body: &str, name: &str) -> PayloadSchema {
    PayloadSchema::new(message(&validated_pool(body), name)).expect("test schema builds")
}

/// A `name` message of `schema` with `fields` set by name.
pub(crate) fn instance(schema: &PayloadSchema, fields: &[(&str, Value)]) -> DynamicMessage {
    let mut message = DynamicMessage::new(schema.message().clone());
    for (name, value) in fields {
        message.set_field_by_name(name, value.clone());
    }
    message
}
