# Appendix A — Protobuf files

## A.1 `ostrel/options.proto`

```proto
syntax = "proto3";
package ostrel;

import "google/protobuf/descriptor.proto";

option java_package = "io.github.naharoo.ostrel.options";
option go_package = "ostrel.io/gen/ostrel/options";

extend google.protobuf.MethodOptions  { OpOptions op = 50100; }
extend google.protobuf.ServiceOptions { OpOptions service_defaults = 50101; }

enum Dispatch { DISPATCH_UNSPECIFIED = 0; UNICAST = 1; BROADCAST = 2; }
enum Delivery { DELIVERY_UNSPECIFIED = 0; AT_MOST_ONCE = 1; AT_LEAST_ONCE = 2; }
enum JsonUnknownFields { JSON_UNKNOWN_FIELDS_UNSPECIFIED = 0; REJECT = 1; IGNORE = 2; }

message OpOptions {
  Dispatch dispatch = 1;
  Delivery delivery = 2;
  optional string timeout = 3;
  optional string attempt_timeout = 4;
  optional string wait_for_responder = 5;
  Idempotency idempotency = 6;
  Retry retry = 7;
  optional uint32 max_redeliveries = 8;
  repeated string errors = 9;
  Authz authz = 10;
  repeated string expose = 11;
  GroupSelection group_selection = 12;
  Collect collect = 13;
  StreamOptions stream = 14;
  optional string progress_interval = 15;
  repeated Quota quotas = 16;
  optional uint64 max_request_bytes = 17;
  optional uint64 max_response_bytes = 18;
  optional uint32 group_max_in_flight = 19;
  optional string result_retention = 20;
  optional bool encrypt_payloads = 21;
  optional bool inspectable = 22;
  optional bool log_payloads = 23;
  JsonUnknownFields json_unknown_fields = 24;
  optional bool forward_token = 25;
}

message Idempotency {
  oneof source {
    string key_field = 1;
    bool key_header = 2;
  }
  optional string window = 3;
  optional string scope = 4;
  optional uint64 max_cached_result_bytes = 5;
}

message Retry {
  optional uint32 max_attempts = 1;
  Backoff backoff = 2;
  repeated RetryOn retry_on = 3;
  optional bool prefer_different_responder = 4;
}

message Backoff {
  optional string initial = 1;
  optional double multiplier = 2;
  optional string max = 3;
  Jitter jitter = 4;
}

enum Jitter { JITTER_UNSPECIFIED = 0; NONE = 1; FULL = 2; EQUAL = 3; }

enum RetryOn {
  RETRY_ON_UNSPECIFIED = 0;
  NO_RESPONDERS = 1;
  THROTTLED = 2;
  OVERLOADED = 3;
  APP_ERROR_RETRYABLE = 4;
  UNAVAILABLE = 5;
  RESPONDER_LOST = 6;
  RESPONDER_FAILED = 7;
  ATTEMPT_TIMEOUT = 8;
}

message Authz {
  optional string call = 1;
  optional string serve = 2;
  optional string cancel = 3;
}

message GroupSelection {
  enum Mode { MODE_UNSPECIFIED = 0; ANY = 1; PREFERRED = 2; TARGETED = 3; }
  Mode mode = 1;
  repeated string preferred = 2;
  optional string target = 3;
  map<string, string> prefer_instance_labels = 4;
  optional string prefer_instance_wait = 5;
}

message Collect {
  enum Policy { POLICY_UNSPECIFIED = 0; ALL = 1; FIRST_OK = 2; QUORUM = 3; }
  Policy policy = 1;
  optional uint32 quorum = 2;
}

message StreamOptions {
  optional uint32 window_items = 1;
  optional uint64 window_bytes = 2;
  optional uint64 max_item_bytes = 3;
  optional uint64 max_items = 4;
  optional string idle_timeout = 5;
  optional bool validate_items = 6;
}

message Quota {
  enum Kind { KIND_UNSPECIFIED = 0; RATE = 1; CONCURRENCY = 2; }
  enum Mode { MODE_UNSPECIFIED = 0; EXACT = 1; LOCAL = 2; }
  string name = 1;
  Kind kind = 2;
  string key = 3;
  optional double rate_per_second = 4;
  optional uint32 burst = 5;
  optional uint32 max_in_flight = 6;
  Mode mode = 7;
}
```

Note: enum value names in proto3 share the package scope; the nested enums above avoid collisions (`GroupSelection.Mode.ANY` etc.). Top-level enum values (`UNICAST`, `AT_MOST_ONCE`, `REJECT`, `NONE`, `FULL`, `NO_RESPONDERS`, …) MUST remain unique across the `ostrel` package; the implementer MUST run `protoc`/`buf lint` on this file in CI.

## A.2 `ostrel/gateway/v1/gateway.proto`

See [§23.2](23-edge-grpc.md) (normative full text).

## A.3 Internal protos [SD]

`proto/ostrel/internal/v1/*.proto` (not a public contract): `CallRecordInit`, `PolicySnapshot` (fully resolved Op Policy as plain values: durations in ms, enums resolved), `ForwardBlob`, `StoredResult`, `AuditEvent`, `WrappedDek`. Their layout is an implementation detail but MUST be versioned (field-number discipline) because records outlive node versions during rolling upgrades.
