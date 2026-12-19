use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::time::Duration;

use ostrel_auth::cel::{
    AttributeValue, Attributes, CelCompiler, CelLimits, ClientIdentity, RequestSchema,
};
use ostrel_gateway_proto::identifiers::{GroupName, OpId};
use prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor};
use protox::Compiler;
use protox::file::{ChainFileResolver, File, FileResolver, GoogleFileResolver};

pub(crate) const ORDERS_PROTO: &str = r#"
syntax = "proto3";
package acme.orders.v1;

import "google/protobuf/duration.proto";
import "google/protobuf/timestamp.proto";

message PlaceOrderRequest {
  string customer_id = 1;
  int64 quantity = 2;
  Address shipping = 3;
  repeated LineItem items = 4;
  map<string, string> tags = 5;
  map<int32, LineItem> items_by_position = 6;
  optional string coupon = 7;
  Priority priority = 8;
  google.protobuf.Timestamp requested_at = 9;
  repeated string notes = 10;
  bool express = 11;
  oneof payment {
    string card_token = 12;
    string invoice_ref = 13;
  }
  bytes signature = 14;
  double discount = 15;
  uint32 batch = 16;
  google.protobuf.Duration hold_for = 17;
  Category category = 18;
}

message Address {
  string city = 1;
  string country = 2;
}

message LineItem {
  string sku = 1;
  int32 count = 2;
}

message Category {
  string name = 1;
  Category parent = 2;
}

message CancelOrderRequest {
  string order_id = 1;
}

enum Priority {
  PRIORITY_UNSPECIFIED = 0;
  PRIORITY_HIGH = 1;
}
"#;

struct InMemoryFile {
    name: &'static str,
    source: &'static str,
}

impl FileResolver for InMemoryFile {
    fn open_file(&self, name: &str) -> Result<File, protox::Error> {
        if name == self.name {
            File::from_source(name, self.source)
        } else {
            Err(protox::Error::file_not_found(name))
        }
    }
}

/// One pool for the whole test run: a request is evaluated only against the descriptors it was compiled for, and two
/// compilations of the same source yield distinct pools.
fn orders_pool() -> &'static DescriptorPool {
    static POOL: OnceLock<DescriptorPool> = OnceLock::new();
    POOL.get_or_init(|| {
        let mut resolver = ChainFileResolver::new();
        resolver.add(InMemoryFile {
            name: "acme/orders/v1/orders.proto",
            source: ORDERS_PROTO,
        });
        resolver.add(GoogleFileResolver::new());
        let mut compiler = Compiler::with_file_resolver(resolver);
        compiler.open_file("acme/orders/v1/orders.proto").unwrap();
        compiler.descriptor_pool()
    })
}

pub(crate) fn message_descriptor(full_name: &str) -> MessageDescriptor {
    orders_pool().get_message_by_name(full_name).unwrap()
}

pub(crate) fn place_order() -> MessageDescriptor {
    message_descriptor("acme.orders.v1.PlaceOrderRequest")
}

pub(crate) fn place_order_schema() -> RequestSchema {
    RequestSchema::Message(place_order())
}

pub(crate) fn empty_place_order() -> DynamicMessage {
    DynamicMessage::new(place_order())
}

pub(crate) fn limits() -> CelLimits {
    CelLimits::new(4096, 100_000, Duration::from_hours(1)).unwrap()
}

pub(crate) fn compiler() -> CelCompiler {
    CelCompiler::new(limits())
}

pub(crate) fn client(id: &str, labels: &[(&str, &str)]) -> ClientIdentity {
    ClientIdentity {
        id: id.to_owned(),
        labels: labels
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect::<BTreeMap<_, _>>(),
    }
}

pub(crate) fn attributes(entries: &[(&str, AttributeValue)]) -> Attributes {
    entries
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect()
}

pub(crate) fn text(value: &str) -> AttributeValue {
    AttributeValue::String(value.to_owned())
}

pub(crate) const PLACE_ORDER_OP: &str = "acme.orders.v1.Orders/PlaceOrder";

pub(crate) fn op() -> OpId {
    PLACE_ORDER_OP.parse().unwrap()
}

pub(crate) fn group(name: &str) -> GroupName {
    name.parse().unwrap()
}
