# 23. Edge: gRPC gateway protocol

## 23.1 Overview

The gRPC listener serves Ostrel's **own fixed service** `ostrel.gateway.v1.Gateway`. It never serves user contract services directly; user payloads travel as opaque bytes. The full proto is below (normative; also in `proto/ostrel/gateway/v1/gateway.proto`).

| RPC | Kind | Used by | Purpose |
|---|---|---|---|
| `Invoke` | bidi stream, one per call | callers | every exchange pattern; first client frame is `CallHeader` |
| `Attach` | bidi stream | callers | attach/re-attach to an existing request-response call |
| `Cancel` | unary | callers | cancel by call_id or (op, idempotency key) |
| `GetCall` | unary | callers | poll call status/result |
| `Session` | bidi stream, one per responder process (per node connection) | responders | registrations, invocations, results, heartbeats, credits, cancels, re-auth |

SDK identification: every RPC carries metadata `ostrel-sdk: <sdk-name>/<semver>` (e.g. `ostrel-java/1.4.2`) and `ostrel-capabilities: <comma-separated list>`; nodes apply the support window ([§30.9](30-sdks-codegen.md)) to every RPC, not only Sessions, and record SDK versions per client for the Control plane. A missing `ostrel-sdk` header is treated as an unknown SDK (allowed, logged) [SD].

Every RPC that names a call by its id (`GetCall`, `Attach`, and `Cancel` by call id) answers a call whose op this listener does not expose exactly as a call that does not exist ([§17](17-cancellation-detach-attach.md)).

Authentication: every RPC carries `authorization: Bearer <client access token>` metadata (unless the listener sets `require_client_auth: false`, in which case user tokens are used as on `CallHeader.on_behalf_of`). Invalid/missing → gRPC status `UNAUTHENTICATED` before any frame is processed; where the listener sets `require_client_auth: false`, a client token that is offered is judged as before and identifies its client, a new call there needs a user token, a request that carries neither a client token nor a user token is refused `UNAUTHENTICATED` once its header or request is read (in a `Final` frame on `Invoke` and `Attach`, as a unary status on `Cancel` and `GetCall`, which carries the rejection's detail code, where it has one, in the `ostrel-detail-code` key of its trailing metadata [SD] ([ADR 0298](../adr/0298-a-unary-grpc-refusal-carries-its-detail-code-in-trailing-metadata.md))), and a `Session` there still needs its client token [SD] ([ADR 0266](../adr/0266-the-gateway-judges-a-caller-with-no-client-token-when-it-reads-the-call-header-and-a-session-always-needs-a-client-token.md), [ADR 0265](../adr/0265-a-client-token-identifies-its-client-on-a-listener-that-requires-no-client-auth-and-only-the-admission-of-a-call-needs-a-user-token.md)). Outcomes of calls are carried **in frames**; the gRPC status of `Invoke`/`Attach` is `OK` whenever a `Final` frame was sent. Transport-level problems use standard gRPC statuses (`UNAVAILABLE` on drain without `Moved`, `RESOURCE_EXHAUSTED` for connection limits, `INVALID_ARGUMENT` for protocol violations such as a missing first `CallHeader`).

## 23.2 `gateway.proto`

```proto
syntax = "proto3";
package ostrel.gateway.v1;

import "google/protobuf/duration.proto";
import "google/protobuf/struct.proto";
import "google/protobuf/timestamp.proto";

service Gateway {
  rpc Invoke(stream InvokeClientFrame) returns (stream InvokeServerFrame);
  rpc Attach(stream AttachClientFrame) returns (stream InvokeServerFrame);
  rpc Cancel(CancelRequest) returns (CancelResponse);
  rpc GetCall(GetCallRequest) returns (CallStatus);
  rpc Session(stream SessionClientFrame) returns (stream SessionServerFrame);
}

// ───────────────────────────── common ─────────────────────────────
enum ExchangePattern {
  EXCHANGE_PATTERN_UNSPECIFIED = 0;
  REQUEST_RESPONSE = 1; REQUEST_STREAM = 2; STREAM_REQUEST = 3; CHANNEL = 4;
}
enum OutcomeCode {
  OUTCOME_CODE_UNSPECIFIED = 0;
  OK = 1; APP_ERROR = 2; REJECTED = 3; THROTTLED = 4; OVERLOADED = 5; NO_RESPONDERS = 6;
  UNAVAILABLE = 7; RESPONDER_LOST = 8; RESPONDER_FAILED = 9; DEADLINE_EXCEEDED = 10; CANCELLED = 11;
  STREAM_INTERRUPTED = 12; INCOMPLETE = 13; IDEMPOTENCY_CONFLICT = 14; RESULT_EXPIRED = 15; INTERNAL = 16;
}
enum Executed { EXECUTED_UNSPECIFIED = 0; NO = 1; YES = 2; UNKNOWN = 3; }
enum RejectReason {
  REJECT_REASON_UNSPECIFIED = 0;
  UNAUTHENTICATED = 1; PERMISSION_DENIED = 2; INVALID_ARGUMENT = 3; NOT_FOUND = 4;
  PAYLOAD_TOO_LARGE = 5; UNSUPPORTED = 6; POLICY_INVALID = 7; INCOMPATIBLE_CONTRACT = 8; SDK_UNSUPPORTED = 9;
}
message AppError { string type = 1; bytes payload = 2; bool retryable = 3; string message = 4; }
message Outcome {
  OutcomeCode code = 1; Executed executed = 2; RejectReason reject_reason = 3; AppError app_error = 4;
  string detail = 5; string detail_code = 6; uint32 attempts = 7;
  google.protobuf.Duration retry_after = 8; string call_id = 9;
  QuotaLimit quota_limit = 10;   // [SD] THROTTLED by a quota: which one and what it allows
}
message QuotaLimit { string quota = 1; uint32 limit = 2; google.protobuf.Duration window = 3; }
message TraceContext { string traceparent = 1; string tracestate = 2; string baggage = 3; }
message Item { uint64 seq = 1; bytes payload = 2; }
message Credits { uint32 items = 1; uint64 bytes = 2; }           // additive grant
message Progress { optional uint32 percent = 1; string message = 2; google.protobuf.Timestamp at = 3; }
message BranchResult { string group = 1; Outcome outcome = 2; bytes payload = 3; }

// ───────────────────────────── callers ─────────────────────────────
message InvokeClientFrame {
  oneof frame {
    CallHeader header = 1;       // MUST be the first frame, exactly once
    Item item = 2;               // caller → responder items (STREAM_REQUEST, CHANNEL)
    Credits credits = 3;         // caller grants for responder → caller items
    HalfClose half_close = 4;
    CancelCall cancel = 5;
    Detach detach = 6;
  }
}
message CallHeader {
  string op = 1;                                     // OpId
  optional bytes payload = 2;                        // request (REQUEST_RESPONSE/REQUEST_STREAM); optional item #1 otherwise
  string on_behalf_of = 3;                           // raw user JWT, optional
  string idempotency_key = 4;                        // key_header mode
  google.protobuf.Duration timeout = 5;              // tighten only
  google.protobuf.Duration wait_for_responder = 6;   // tighten only
  uint32 max_attempts = 7;                           // tighten only (0 = policy)
  string target_group = 8;                           // TARGETED only
  map<string, string> metadata = 9;                  // allow-listed prefixes (§23.3)
  TraceContext trace = 10;
  uint32 initial_credits = 11;                       // initial grant for responder → caller items, in items (0 = policy window_items; capped by it)
  string descriptor_hash = 12;                       // caller's compiled contract hash (diagnostics)
  string client_request_id = 13;                     // SDK-generated per logical call (logs)
  string type_name = 14;                             // fully-qualified request message type; if set, MUST match the op's
                                                     // request type (else REJECTED/INVALID_ARGUMENT)
  uint64 initial_credit_bytes = 15;                  // initial grant for responder → caller items, in bytes (0 = policy window_bytes; capped by it)
}
message HalfClose { uint64 seq = 1; }                // seq of the END marker: one past the last item the caller sent on `up`
message CancelCall { string reason = 1; }
message Detach {}

message InvokeServerFrame {
  oneof frame {
    Accepted accepted = 1;       // first server frame after admission (absent when the call ends at admission: REJECTED/THROTTLED/IDEMPOTENCY_CONFLICT/RESULT_EXPIRED/UNAVAILABLE/INTERNAL → Final directly)
    Item item = 2;               // responder → caller items
    Credits credits = 3;         // grants for caller → responder items
    Progress progress = 4;       // the call's last reported progress; only to a caller that lists the progress capability
    BranchResult branch = 5;     // broadcast, one per branch of Final (as it ends, the rest at the decision), before Final; only to a caller that lists the
                                 // broadcast capability
    Final final = 6;             // last frame
    Moved moved = 7;             // node draining (request-response only): after Accepted, re-attach elsewhere; before Accepted it is a
                                 // break before acceptance: the SDK resubmits only a call its contract marks resubmittable, never another
    Keepalive keepalive = 8;     // every invoke_keepalive_interval (§6.6)
  }
}
message Keepalive {}
message Accepted {
  string call_id = 1;
  bool attached = 2;                                  // joined an existing call by its idempotency key (dedup), or by Attach
  bool deprecated = 3;
  uint32 revision = 4;
  google.protobuf.Timestamp deadline = 5;             // this attachment's deadline
  google.protobuf.Duration effective_timeout = 6;
  uint32 effective_max_attempts = 7;
  google.protobuf.Duration effective_wait_for_responder = 8;
  google.protobuf.Duration keepalive_interval = 9;    // the invoke_keepalive_interval of the node: the caller reads a stream as broken after
                                                      // 3 consecutive missed keepalives; unset = the SDK default
  uint32 up_credits = 10;                             // the initial grant of `up` in items the caller counts its items against; 0 where the call has no `up`, and in the Accepted of an attach
  uint64 up_credit_bytes = 11;                        // the same grant in bytes
}
message Final { Outcome outcome = 1; bytes payload = 2; repeated BranchResult branches = 3; }
message Moved { string reason = 1; }

message AttachClientFrame {
  oneof frame { AttachHeader header = 1; CancelCall cancel = 2; Detach detach = 3; }
}
message AttachHeader {
  string call_id = 1;
  google.protobuf.Duration timeout = 2;               // attachment deadline (tightened to op timeout)
  TraceContext trace = 3;
  string on_behalf_of = 4;                            // optional (§17.4); the creating client may always attach
  string expected_op = 5;                             // optional: the op the party expects the call to be of; empty expects none
}

message CancelRequest {
  oneof selector { string call_id = 1; KeySelector key = 2; }
  string reason = 3;
  string on_behalf_of = 4;
}
// Cancels the call the live Dedup Record of (op, the caller's scope, key) names. NOT_FOUND in the answer means that no call this
// party may cancel holds the key in its scope now: the key is unused, or held in another scope, or held by a call whose cancel rule
// refuses the party; the answer does not say which, and a caller must not read it as "the call has ended" (a cancel of an unclaimed
// call completes it and releases its record, so the same cancel sent again finds none). The call this caller cancelled is read by the
// call_id its first answer carried (CancelResponse.status.call_id), never by the key again.
// Served to a caller that lists the cancel_by_key capability; any other is answered UNIMPLEMENTED (ADR 0142).
message KeySelector { string op = 1; string idempotency_key = 2; }
message CancelResponse { CallStatus status = 1; }

message GetCallRequest { string call_id = 1; bool include_result = 2; string on_behalf_of = 3; }
enum CallState {
  CALL_STATE_UNSPECIFIED = 0; ADMITTED = 1; WAITING = 2; QUEUED = 3; RUNNING = 4; BACKOFF = 5; COMPLETED = 6;
}
message CallStatus {
  string call_id = 1; string op = 2; CallState state = 3; bool cancel_requested = 4;
  google.protobuf.Timestamp deadline = 5; Progress progress = 6;
  Outcome outcome = 7; bytes payload = 8; repeated BranchResult branches = 9;
}

// ───────────────────────────── responders ─────────────────────────────
message AttemptRef { string call_id = 1; string branch = 2; uint32 attempt = 3; }

message SessionClientFrame {
  oneof frame {
    Hello hello = 1;                     // MUST be first
    Register register = 2;
    Deregister deregister = 3;
    GrantInvocations grant = 4;
    Heartbeat heartbeat = 5;
    Result result = 6;
    SessionItem item = 7;                // responder → caller stream item
    SessionCredits stream_credits = 8;   // responder grants for caller → responder items
    SessionHalfClose half_close = 9;
    ReAuth reauth = 10;
    Drain drain = 11;
  }
}
message Hello {
  string sdk = 1;                        // "ostrel-rust" | "ostrel-java" | "ostrel-ts" | "ostrel-python"
  string sdk_version = 2;                // semver
  string protocol = 3;                   // "ostrel.gateway.v1"
  repeated string capabilities = 4;      // §30.9
  reserved 5;
  reserved "instance_labels";
  Resume resume = 6;
}
message Resume { string previous_session_id = 1; repeated Register registrations = 2; repeated AttemptRef in_flight = 3; }
message Register {
  string reg_ref = 1;                    // client-chosen correlation id
  string reg_id = 2;                     // set on resume
  string group = 3;
  repeated string ops = 4;
  uint32 capacity = 5;
  bytes descriptor_set = 6;              // canonical FileDescriptorSet of the ONE contract all `ops` belong to
  string descriptor_hash = 7;
  map<string, string> labels = 8;        // the labels of this registration, and the only place labels travel
}
message Deregister { string reg_id = 1; }
message GrantInvocations { string reg_id = 1; uint32 n = 2; }   // additive
message Heartbeat {
  reserved 2;
  reserved "regs";
  repeated AttemptHeartbeat in_flight = 1;
}
message AttemptHeartbeat { AttemptRef ref = 1; Progress progress = 2; }   // progress optional (set only on ctx.progress)
message Result {
  AttemptRef ref = 1;
  oneof result { bytes payload = 2; AppError app_error = 3; Failure failure = 4; CancelAck cancelled = 5; }
}
message Failure { string detail = 1; string detail_code = 2; }
message CancelAck {}
message SessionItem { AttemptRef ref = 1; uint64 seq = 2; bytes payload = 3; }
message SessionCredits { AttemptRef ref = 1; uint32 items = 2; uint64 bytes = 3; }
message SessionHalfClose { AttemptRef ref = 1; uint64 seq = 2; }   // seq of the END marker: one past the last item the sender sent on that channel
message ReAuth { string access_token = 1; }
// The responder grants no more credits and starts to close. The responder keeps running its handlers and reporting their results as
// always. On a Session without drain_ack nothing answers Drain, and an invocation the node had claimed before it read Drain can still
// arrive and runs if the responder is still open; the responder closes when its handlers end or its drain timeout runs out. On a
// Session whose node listed drain_ack, closing the Session waits for Drained (bounded by the same drain timeout), and until Drained
// the responder still accepts and runs any Invocation it is sent.
message Drain {}
// The node's answer to Drain, sent only to a Session whose Hello and Welcome both list the drain_ack capability: every invocation the
// node sent before it is on the Session and no invocation follows it, so the responder may finish what it holds and close. Once a node
// reads Drain it starts no new claim for that Session; a claim it began before it whose answer is unknown is repeated within the claim
// replay window, and every invocation it had claimed for the Session, what such a repeat returns included, is sent before Drained.
message Drained {}

message SessionServerFrame {
  oneof frame {
    Welcome welcome = 1;
    Registered registered = 2;
    RegisterFailed register_failed = 3;
    Invocation invocation = 4;
    HeartbeatAck heartbeat_ack = 5;
    ResultAck result_ack = 6;
    CancelInvocation cancel = 7;
    SessionItem item = 8;                  // caller → responder items
    SessionCredits stream_credits = 9;     // grants for responder → caller items
    SessionHalfClose half_close = 10;      // caller half-closed
    StreamEnd stream_end = 11;             // stream terminated by Ostrel (cancel, interrupt, deadline, idle)
    ReAuthOk reauth_ok = 12;
    GoAway go_away = 13;
    Drained drained = 14;                  // answers Drain
  }
}
message Welcome {
  string session_id = 1; string node_id = 2; repeated string capabilities = 3;
  google.protobuf.Duration lease_ttl = 4; google.protobuf.Duration heartbeat_interval = 5;
  google.protobuf.Timestamp token_expires_at = 6;
  SdkStatus sdk_status = 7;                // SUPPORTED | DEPRECATED (warn) ; unsupported → session closed
  repeated AttemptRef gone = 8;            // resumed attempts that are no longer valid
}
enum SdkStatus { SDK_STATUS_UNSPECIFIED = 0; SUPPORTED = 1; DEPRECATED = 2; }
message Registered { string reg_ref = 1; string reg_id = 2; google.protobuf.Timestamp lease_expires_at = 3; }
message RegisterFailed { string reg_ref = 1; RejectReason reason = 2; repeated string violations = 3; }
message Invocation {
  AttemptRef ref = 1;
  string op = 2;
  uint32 revision = 3;
  ExchangePattern exchange_pattern = 4;
  google.protobuf.Timestamp deadline = 5;
  uint32 attempt = 6;
  string idempotency_key = 7;
  optional bytes payload = 8;
  map<string, string> metadata = 9;
  TraceContext trace = 10;                 // context of Ostrel's attempt span
  Identity client = 11;
  Identity user = 12;                      // empty if no on-behalf-of identity
  string tenant = 13;
  string forwarded_token = 14;             // only if op has forward_token: true
  uint32 initial_credits = 15;             // initial grant for responder → caller items, in items
  google.protobuf.Timestamp lease_expires_at = 16;
  repeated string declared_errors = 17;
  google.protobuf.Duration progress_interval = 18;   // unset = no progress requirement
  google.protobuf.Timestamp attempt_deadline = 19;   // claimed_at + attempt_timeout, unset if none
  string request_type = 20;                          // fully-qualified request message type
  string response_type = 21;                         // fully-qualified response message type
  StreamLimits stream = 22;                          // streaming ops only
  string reg_id = 23;                                // the registration the attempt was claimed through
  google.protobuf.Duration time_left = 24;           // what the attempt has left when the node hands this frame to the connection; unset where the node could not read Backend time
  uint64 initial_credit_bytes = 25;                  // initial grant for responder → caller items, in bytes
}
message StreamLimits { uint32 window_items = 1; uint64 window_bytes = 2; uint64 max_item_bytes = 3; uint64 max_items = 4; }
message Identity {
  string id = 1;
  reserved 2;
  reserved "attributes";
  map<string, string> labels = 3;
  map<string, AttributeValue> attributes = 4;   // a user's attributes, each keeping its type: a 64-bit integer stays exact
}
message AttributeValue {
  oneof kind { string string_value = 1; bool bool_value = 2; sint64 int_value = 3; StringList string_list_value = 4; }
}
message StringList { repeated string values = 1; }
message HeartbeatAck { repeated RegState registrations = 1; repeated AttemptState attempts = 2; }
message RegState { string reg_id = 1; bool live = 2; google.protobuf.Timestamp lease_expires_at = 3; }
message AttemptState {
  AttemptRef ref = 1;
  enum State { STATE_UNSPECIFIED = 0; RUNNING = 1; CANCEL_REQUESTED = 2; GONE = 3; }
  State state = 2; string cancel_reason = 3;
}
message ResultAck { AttemptRef ref = 1; bool accepted = 2; bool retry = 3; }
message CancelInvocation { AttemptRef ref = 1; string reason = 2; }
message StreamEnd { AttemptRef ref = 1; Outcome outcome = 2; }
message ReAuthOk { google.protobuf.Timestamp expires_at = 1; }
message GoAway { string reason = 1; google.protobuf.Duration reconnect_after = 2; }
```

## 23.3 Frame rules

1. `Invoke`: the first client frame MUST be `header`. A call to an op of a streaming exchange pattern from a caller whose `ostrel-capabilities` do not list `streams` ends `REJECTED/UNSUPPORTED` ([ADR 0237](../adr/0237-a-node-reads-the-protocol-and-the-capabilities-of-its-clients-and-gates-only-streams.md)). For `REQUEST_RESPONSE` the payload MUST be in the header. The node replies `Accepted` (or `Final` for REJECTED/THROTTLED/IDEMPOTENCY_CONFLICT/RESULT_EXPIRED, and for the admission ends [§11.1](11-call-lifecycle.md) names: UNAVAILABLE and INTERNAL). For `REQUEST_RESPONSE`, the client may then only send `cancel` or `detach`; any other frame → stream error `INVALID_ARGUMENT`. The `Accepted` of a caller that joined a call by its idempotency key carries the values of the call it joined ([§14.5](14-idempotency-dedup.md)). A caller of a streaming call that detaches, closes its stream or is found gone by a write cancels its call `CANCELLED/CALLER_DETACHED` ([§16.7](16-streaming.md)), unless the node is draining when it is found gone: the departure rule is the one of the HTTP listener [SD] ([§24.5](24-edge-http.md), [ADR 0342](../adr/0342-a-departure-is-one-rule-on-both-edges-and-a-write-that-finds-the-caller-gone-is-one-too.md)).
2. Items carry contiguous `seq` from 1 per direction (if `CallHeader.payload` is present for `STREAM_REQUEST`/`CHANNEL`, it is item 1 and counts against the initial grant of `up`). The node assigns nothing; SDKs number items and half-closes: `HalfClose.seq` and `SessionHalfClose.seq` are one past the last item the SDK sent on that channel (1 when it sent none).
3. Credits are additive. The node never sends more items than granted (items and bytes). Initial grants: the grant of responder → caller items is `CallHeader.initial_credits` items and `CallHeader.initial_credit_bytes` bytes, each 0 meaning the policy's `window_items`/`window_bytes` and each capped by it, which the node hands to the responder in `Invocation.initial_credits` and `Invocation.initial_credit_bytes`; the grant of caller → responder items is the policy's `window_items`/`window_bytes`, which the node tells its caller in `Accepted.up_credits` and `Accepted.up_credit_bytes` (0 and 0 where the call has no `up`) so that the caller counts its items against it ([ADR 0254](../adr/0254-accepted-carries-the-initial-grant-of-up-so-a-caller-can-count-its-items-against-it.md)); node → caller (`Credits`) mirrors the responder's grants. The node opens both channels (the grants above, then the first item) before it dispatches the call, and tells the Responder, in `Invocation.stream`, the limits of the op's stream policy (`max_items` 0 meaning no limit) and, as `Invocation.payload`, the request of a `REQUEST_STREAM` or item 1 of `up` where the caller sent one, so that the Responder reads `up` from item 2 [SD] ([ADR 0245](../adr/0245-a-streaming-call-is-admitted-with-its-channels-open-and-its-invocation-is-told-from-them.md)).
4. `Final` is always the last server frame; the server then completes the RPC with status OK.
5. Custom metadata (`CallHeader.metadata`): keys lowercase, MUST start with one of `metadata.allowed_prefixes`, ≤ `metadata.max_entries`, total ≤ `metadata.max_total_bytes`; forwarded unchanged to responders in `Invocation.metadata`. Ostrel-reserved names never forwarded: `authorization`, `ostrel-*`, `grpc-*`, `traceparent`, `tracestate`, `baggage`.
6. `Session`: first client frame MUST be `hello`, whose `protocol` MUST be `ostrel.gateway.v1`: any other, an empty one included, is refused with `INVALID_ARGUMENT` before the Session opens; until `welcome`, no other frames. Multiple `register` frames allowed. A `register` of an op of a streaming exchange pattern from a responder whose `hello` does not list `streams` is refused `RegisterFailed{UNSUPPORTED}`. The node sends `invocation` only for registrations with credits. `result` for an attempt not owned by this session's registrations (and not resumed) → `ResultAck{accepted:false}`. Each `invocation` names the registration it was claimed through in `reg_id`, and the contract's own request and response message types in `request_type` and `response_type`. A node answers `drain` with `drained` only on a Session whose `hello` lists `drain_ack`: once it reads `drain` it starts no new claim for that Session (a claim it began before it whose answer is unknown is repeated within the claim replay window, and what such a repeat returns is sent before `drained`) [SD], it sends every invocation it had claimed for the Session before it sends `drained`, and no `invocation` follows `drained`. A claim whose answer is unknown (the Backend lost it, or failed it in a way that does not say it took nothing) may have claimed invocations: the node repeats that claim as it was made, at the cadence of its claim tick, also when the registration it was made for was given up in the meantime, sends what it returns, and sends `drained` once every claim of the Session is answered, or given up when the Backend can no longer replay it, which is 60 s after its first try [SD]. From `drain` on, on every Session, the node advertises no credits for its registrations, a `grant` adds none, and a `register` is refused: the Session is closed with `INVALID_ARGUMENT` [SD]. A node sends `branch` frames only to a caller that lists `broadcast`, and `progress` frames only to one that lists `progress`. A registration has the `labels` its `Register` declares and no other: a `Register` that breaks the bounds of an instance's labels is refused alone with `INVALID_ARGUMENT` [SD]. A node sends `time_left` in every `Invocation`: what the attempt has left when the node hands the frame to the connection, computed from the earlier of the call's deadline and the attempt's own and the node's clock, never negative (zero where that instant has come) and read after the node has waited for room in the stream, and unset where the node could not read its Backend's time [SD]. A responder stops the handler when that time has passed on its monotonic clock, counted from when it reads the frame, and never reads its wall clock for a stop; an invocation without it has no stop of the responder's own, and the node's stop notice ends the handler; `deadline` and `attempt_deadline` stay for display [SD]. An `Invocation` can name a `reg_id` the responder has already given up (the Backend still held that registration when a repeated claim returned it): the node may send it, and the responder answers it as an invocation it cannot serve, which the SDK does by failing that attempt with an error that names the `reg_id`. [SD]
7. Keepalive: HTTP/2 PING both ways ([§6.6](06-deployment-runtime.md)). Session heartbeats are independent of PINGs.
8. Max message size: listener default 32 MiB [SD] (≥ caps + framing), which is the listener's `max_message_bytes`: the config check of a `grpc` listener keeps it at least the larger of `caps.max_request_bytes` and `caps.max_response_bytes` plus 17 bytes of framing, 286 of a sealed payload's envelope ([§27.2](27-payload-encryption.md): 3 bytes of header, a DEK id of at most 255 bytes, the 12-byte nonce and the 16-byte tag) and 2048 of the names an op's frame carries, which the registry bounds (`OP_NAMES_TOO_LONG`, [§9.6](09-registry.md)), so that a payload at a cap is carried [SD] ([ADR 0629](../adr/0629-the-names-of-an-op-are-bounded-at-contract-time-so-the-floor-of-a-listeners-message-can-count-them.md)). The floor also counts the fields a frame carries beside a payload, each of which a node refuses a call over. A user token (8192 bytes), the identity of a user (8192 bytes of its message: the subject as the id and each attribute with its name, its value and the tags and lengths that frame them), the tenant (256) and each part of the trace context (a `traceparent` of 55, a `tracestate` of 512, the baggage of 4096) are refused by `REJECTED/INVALID_ARGUMENT`, `detail_code: FIELD_TOO_LARGE`, whose detail names the field and both sizes. The idempotency key (256) and the custom metadata (the listener's `metadata.max_entries` and `metadata.max_total_bytes`) are refused by their own rules, `REJECTED/INVALID_ARGUMENT` with no detail code. The floor adds the framing of each metadata entry the config allows and of each bounded field [SD] ([ADR 0716](../adr/0716-the-fields-a-frame-carries-beside-a-payload-have-bounds-and-the-floor-of-a-listener-s-message-counts-them.md)). What no rule bounds is the identity of the Client (its id and labels, which the registry of the operator's own config holds), the attempt and registration ids a node generates, the timestamps and the stream limits. The floor also holds 512 bytes for the fixed fields of an invocation (the attempt, registration and call ids, the numbers and the timestamps), and a test builds the largest invocation and the largest call header and holds both to the floor [SD]. On a Broadcast the branches share one frame, so the limit must also leave room for every branch together. A Broadcast `Final` whose frame would pass the limit is not sent: the call ends `RESPONDER_FAILED/PAYLOAD_TOO_LARGE` with the outcome of each branch and no payload [SD] ([ADR 0625](../adr/0625-a-broadcast-final-over-the-largest-message-ends-responder-failed-payload-too-large.md)) ([ADR 0326](../adr/0326-the-largest-message-of-a-grpc-listener-holds-the-larger-cap-and-its-framing.md), [ADR 0333](../adr/0333-the-largest-message-of-a-grpc-listener-is-a-floor-above-the-caps-and-not-a-guarantee-that-a-payload-at-a-cap-is-carried.md)).
9. Connections: a node sets `TCP_NODELAY` on every connection a listener accepts (data, control and ops), so that a small frame is sent at once and not held back for the acknowledgement of the one before it; there is no configuration key for it [SD].
10. Concurrent streams: a data listener advertises its `max_concurrent_streams_per_connection` in the HTTP/2 SETTINGS of every connection it accepts, and refuses a stream past it with the HTTP/2 reset `REFUSED_STREAM` before any frame of that stream is read, so a request so refused was never written and may be sent again; the streams of one connection do not count against another. The control and ops ports have no such key and advertise a fixed limit of 100 concurrent streams per connection [SD], because the ops port takes connections with no client authentication, and a connection to it must not hold an unbounded number of streams.
11. User streams: a gRPC listener lets one user (the subject of its user token, with its issuer) hold at most the listener's `max_streams_per_user` (64 by default) long streams (`Invoke` and `Attach` streams, each holding a stream slot) open at once on this listener of this node [SD] ([ADR 0743](../adr/0743-a-user-holds-a-capped-number-of-long-streams-on-a-grpc-listener-of-one-node.md), [ADR 0714](../adr/0714-the-cap-of-a-user-s-long-grpc-streams-is-the-listener-key-max-streams-per-user-64-by-default.md)); the next RPC of that user is refused with `RESOURCE_EXHAUSTED` before its call is admitted. The count is per node and per listener, so a user holds the cap on each. A caller that sends no user token is not counted: its streams are bounded by the listener's `max_connections` and `max_concurrent_streams_per_connection` and by its client's quotas.

## 23.4 Session invocation mapping

| Exchange pattern | Node → responder | Responder → node |
|---|---|---|
| request-response | `Invocation(payload)` | `Result` |
| request-stream | `Invocation(payload, initial_credits)` | `SessionItem`*, then `Result` (payload empty = OK end; or error) |
| stream-request | `Invocation(payload?)`, `SessionItem`*, `SessionHalfClose` | `SessionCredits`*, `Result(payload)` |
| channel | `Invocation(payload?)`, `SessionItem`*, `SessionHalfClose`? | `SessionItem`*, `SessionCredits`*, `SessionHalfClose`?, `Result` |

`StreamEnd` tells the responder the stream was terminated (cancel/interruption/deadline/idle); the SDK cancels the handler context and stops sending.
