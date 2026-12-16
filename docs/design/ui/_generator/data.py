"""The sample cluster every prototype renders. See ../data.md."""

from datetime import datetime, timedelta, timezone

NOW = datetime(2026, 12, 16, 14, 32, 8, tzinfo=timezone.utc)
CLUSTER = "acme-prod"
BACKEND = "redis (sentinel)"

USER = {"subject": "mara.okafor", "role": "operator", "roles": ["viewer", "operator"]}


def at(seconds_ago):
    return NOW - timedelta(seconds=seconds_ago)


NODES = [
    {"nodeId": "n_0193a1f0-2b3c-7d4e-9f50-61a2b3c4d5e6", "name": "ostrel-0", "version": "1.4.2",
     "started": 6 * 86400 + 3600 * 4, "health": "alive", "leaseEnds": -9, "connections": 412, "sessions": 7,
     "calls": [41, 44, 43, 47, 52, 50, 55, 58, 54, 61, 63, 66]},
    {"nodeId": "n_0193a1f4-8c21-7a03-b6d4-0e9f1c2a3b47", "name": "ostrel-1", "version": "1.4.2",
     "started": 6 * 86400 + 3600 * 4 - 95, "health": "alive", "leaseEnds": -11, "connections": 398, "sessions": 6,
     "calls": [39, 40, 44, 45, 49, 51, 50, 56, 57, 59, 60, 64]},
    {"nodeId": "n_0193a1f9-1d77-7e58-8a2c-5b6e7f809a1b", "name": "ostrel-2", "version": "1.4.1",
     "started": 19 * 86400, "health": "alive", "leaseEnds": -7, "connections": 377, "sessions": 5,
     "calls": [37, 38, 41, 40, 46, 47, 49, 51, 50, 55, 58, 59]},
]

LISTENERS = [
    {"name": "public-grpc", "kind": "grpc", "bind": "0.0.0.0:8443", "expose": ["public"],
     "requireClientAuth": True, "acceptUserAuth": True, "tls": True},
    {"name": "public-http", "kind": "http", "bind": "0.0.0.0:8080", "expose": ["public"],
     "requireClientAuth": True, "acceptUserAuth": True, "tls": True},
    {"name": "internal-grpc", "kind": "grpc", "bind": "0.0.0.0:9443", "expose": ["internal"],
     "requireClientAuth": True, "acceptUserAuth": False, "tls": True},
]

# Cluster gauges, last 12 samples (5 s apart), newest last.
GAUGES = {
    "in_flight": {"label": "Calls in flight", "now": 214, "series": [168, 171, 176, 180, 183, 189, 192, 197, 201, 205, 209, 214], "unit": ""},
    "queue": {"label": "Queue depth", "now": 37, "series": [0, 0, 1, 3, 6, 9, 14, 18, 23, 27, 31, 37], "unit": "", "bad": True},
    "credits": {"label": "Free credits", "now": 148, "series": [190, 182, 176, 171, 166, 160, 158, 155, 152, 150, 149, 148], "unit": ""},
    "registrations": {"label": "Registrations", "now": 21, "series": [21] * 12, "unit": ""},
    "rate": {"label": "Calls / s", "now": 189, "series": [117, 122, 128, 132, 147, 148, 154, 165, 161, 175, 181, 189], "unit": "/s"},
    "errors": {"label": "Failed / min", "now": 23, "series": [1, 0, 2, 1, 3, 4, 6, 9, 12, 15, 19, 23], "unit": "/min", "bad": True},
}

CONTRACTS = [
    {"package": "acme.billing.v1", "revision": 7, "contentHash": "sha256:9f2c4e71a0b85d3c6e1f7a2b9d4c8e05f3a61b7c2d9e4f08a1b6c3d7e2f9a4b1",
     "pushedBy": "p.santos", "pushedAt": 7260, "forced": True, "opCount": 4, "deprecatedOpCount": 0},
    {"package": "acme.orders.v1", "revision": 12, "contentHash": "sha256:4b7e1c9d2a6f3e8b05c7d1a9f4e2b6c83d0a5f7e9b1c4d6a8e2f0b3c5d7a9e1f",
     "pushedBy": "ci:orders-pipeline", "pushedAt": 86400 + 5400, "forced": False, "opCount": 4, "deprecatedOpCount": 1},
    {"package": "acme.inventory.v1", "revision": 4, "contentHash": "sha256:c1d3e5f7a9b2c4d6e8f0a1b3c5d7e9f2a4b6c8d0e1f3a5b7c9d2e4f6a8b0c1d3",
     "pushedBy": "ci:stock-pipeline", "pushedAt": 3 * 86400 + 1200, "forced": False, "opCount": 3, "deprecatedOpCount": 0},
    {"package": "acme.notify.v1", "revision": 3, "contentHash": "sha256:7a9c1e3f5b7d9f1a3c5e7b9d1f3a5c7e9b1d3f5a7c9e1b3d5f7a9c1e3b5d7f9a",
     "pushedBy": "ci:notify-pipeline", "pushedAt": 9 * 86400, "forced": False, "opCount": 2, "deprecatedOpCount": 0},
    {"package": "acme.legacy.v1", "revision": 2, "contentHash": "sha256:e8f0a2c4e6b8d0f2a4c6e8b0d2f4a6c8e0b2d4f6a8c0e2b4d6f8a0c2e4b6d8f0",
     "pushedBy": "j.lindqvist", "pushedAt": 41 * 86400, "forced": False, "opCount": 2, "deprecatedOpCount": 1},
]

BILLING_REVISIONS = [
    {"revision": 1, "contentHash": "sha256:0a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f9", "pushedBy": "ci:billing-pipeline", "pushedAt": 212 * 86400, "forced": False},
    {"revision": 2, "contentHash": "sha256:1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90a", "pushedBy": "ci:billing-pipeline", "pushedAt": 180 * 86400, "forced": False},
    {"revision": 3, "contentHash": "sha256:2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90a1b", "pushedBy": "ci:billing-pipeline", "pushedAt": 131 * 86400, "forced": False},
    {"revision": 4, "contentHash": "sha256:3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c", "pushedBy": "ci:billing-pipeline", "pushedAt": 77 * 86400, "forced": False},
    {"revision": 5, "contentHash": "sha256:4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d", "pushedBy": "ci:billing-pipeline", "pushedAt": 30 * 86400, "forced": False},
    {"revision": 6, "contentHash": "sha256:5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e", "pushedBy": "ci:billing-pipeline", "pushedAt": 6 * 86400, "forced": False},
    {"revision": 7, "contentHash": CONTRACTS[0]["contentHash"], "pushedBy": "p.santos", "pushedAt": 7260, "forced": True},
]

BILLING_OPS = [
    {"op": "acme.billing.v1.Invoices/Issue", "pattern": "REQUEST_RESPONSE", "deprecated": False, "valid": True},
    {"op": "acme.billing.v1.Invoices/Void", "pattern": "REQUEST_RESPONSE", "deprecated": False, "valid": True},
    {"op": "acme.billing.v1.Invoices/Get", "pattern": "REQUEST_RESPONSE", "deprecated": False, "valid": True},
    {"op": "acme.billing.v1.Payments/Capture", "pattern": "REQUEST_RESPONSE", "deprecated": False, "valid": True},
]

DIFF = {
    "package": "acme.billing.v1", "revision": 7, "against": 6, "compatible": False,
    "breaking": [
        {"rule": "FIELD_DELETED", "path": "acme.billing.v1.Invoice.legacy_ref",
         "detail": "field 9 (string legacy_ref) was deleted from a message reachable from Invoices/Issue and Invoices/Get"},
    ],
    "structural": [
        {"element": "message", "name": "acme.billing.v1.TaxServiceBusy", "change": "added"},
        {"element": "field", "name": "acme.billing.v1.Invoice.legacy_ref", "change": "removed", "detail": "9: string"},
        {"element": "field", "name": "acme.billing.v1.Invoice.tax_region", "change": "added", "detail": "12: string"},
        {"element": "field", "name": "acme.billing.v1.IssueInvoiceRequest.request_id", "change": "changed", "detail": "gained (buf.validate.field).string.uuid"},
        {"element": "enum value", "name": "acme.billing.v1.InvoiceState.INVOICE_STATE_DISPUTED", "change": "added", "detail": "5"},
        {"element": "op", "name": "acme.billing.v1.Invoices/Void", "change": "added"},
        {"element": "option", "name": "acme.billing.v1.Invoices/Issue#ostrel.op.retry.retry_on", "change": "changed", "detail": "[OVERLOADED] → [OVERLOADED, APP_ERROR_RETRYABLE, RESPONDER_LOST]"},
    ],
}

PROTO = """syntax = "proto3";

package acme.billing.v1;

import "ostrel/options.proto";
import "buf/validate/validate.proto";

service Invoices {
  rpc Issue(IssueInvoiceRequest) returns (Invoice) {
    option (ostrel.op) = {
      delivery: AT_LEAST_ONCE
      idempotency: { key_field: "request_id" window: "24h" }
      retry: { retry_on: [OVERLOADED, APP_ERROR_RETRYABLE, RESPONDER_LOST] }
      errors: ["acme.billing.v1.TaxServiceBusy", "acme.billing.v1.CustomerBlocked"]
      expose: ["public", "internal"]
      group_selection: { mode: TARGETED target: "request.tenant_region == 'eu' ? 'invoicing-eu' : 'invoicing-us'" }
    };
  }
  rpc Void(VoidInvoiceRequest) returns (Invoice);
  rpc Get(GetInvoiceRequest) returns (Invoice);
}

message IssueInvoiceRequest {
  string request_id = 1 [(buf.validate.field).string.uuid = true];
  string customer_id = 2;
  string tenant_region = 3;
  repeated LineItem lines = 4;
}

message Invoice {
  string id = 1;
  string customer_id = 2;
  InvoiceState state = 3;
  int64 total_minor = 4;
  string currency = 5;
  string tax_region = 12;
}

enum InvoiceState {
  INVOICE_STATE_UNSPECIFIED = 0;
  INVOICE_STATE_DRAFT = 1;
  INVOICE_STATE_ISSUED = 2;
  INVOICE_STATE_PAID = 3;
  INVOICE_STATE_VOID = 4;
  INVOICE_STATE_DISPUTED = 5;
}

message TaxServiceBusy { uint32 retry_after_ms = 1; }
message CustomerBlocked { string reason_code = 1; }"""

# op, contract, pattern, deprecated, valid, dispatch, delivery, expose, liveGroups, liveRegistrations, in_flight, queued, credits
OPS = [
    ("acme.billing.v1.Invoices/Issue", "acme.billing.v1", 7, "REQUEST_RESPONSE", False, True, "UNICAST", "AT_LEAST_ONCE", ["public", "internal"], 2, 6, 48, 37, 12),
    ("acme.billing.v1.Invoices/Void", "acme.billing.v1", 7, "REQUEST_RESPONSE", False, True, "UNICAST", "AT_MOST_ONCE", ["internal"], 2, 6, 1, 0, 12),
    ("acme.billing.v1.Invoices/Get", "acme.billing.v1", 7, "REQUEST_RESPONSE", False, True, "UNICAST", "AT_MOST_ONCE", ["public", "internal"], 2, 6, 3, 0, 12),
    ("acme.billing.v1.Payments/Capture", "acme.billing.v1", 7, "REQUEST_RESPONSE", False, True, "UNICAST", "AT_MOST_ONCE", ["internal"], 1, 2, 2, 0, 9),
    ("acme.inventory.v1.Stock/Recount", "acme.inventory.v1", 4, "REQUEST_RESPONSE", False, True, "BROADCAST", "AT_MOST_ONCE", ["internal"], 3, 5, 2, 0, 31),
    ("acme.inventory.v1.Stock/Release", "acme.inventory.v1", 4, "REQUEST_RESPONSE", False, True, "UNICAST", "AT_MOST_ONCE", ["internal"], 3, 5, 4, 0, 31),
    ("acme.inventory.v1.Stock/Reserve", "acme.inventory.v1", 4, "REQUEST_RESPONSE", False, True, "UNICAST", "AT_LEAST_ONCE", ["internal"], 3, 5, 19, 1, 31),
    ("acme.legacy.v1.Ledger/Post", "acme.legacy.v1", 2, "STREAM_REQUEST", False, False, "UNICAST", "AT_LEAST_ONCE", ["internal"], 0, 0, 0, 0, 0),
    ("acme.legacy.v1.Ledger/Stream", "acme.legacy.v1", 2, "REQUEST_STREAM", True, True, "UNICAST", "AT_MOST_ONCE", ["internal"], 0, 0, 0, 0, 0),
    ("acme.notify.v1.Mailer/Send", "acme.notify.v1", 3, "REQUEST_RESPONSE", False, True, "UNICAST", "AT_LEAST_ONCE", ["internal"], 1, 2, 11, 0, 21),
    ("acme.notify.v1.Push/Fanout", "acme.notify.v1", 3, "REQUEST_RESPONSE", False, True, "BROADCAST", "AT_MOST_ONCE", ["internal"], 1, 2, 0, 0, 21),
    ("acme.orders.v1.Orders/Cancel", "acme.orders.v1", 12, "REQUEST_RESPONSE", False, True, "UNICAST", "AT_MOST_ONCE", ["public"], 1, 6, 6, 0, 75),
    ("acme.orders.v1.Orders/Create", "acme.orders.v1", 12, "REQUEST_RESPONSE", False, True, "UNICAST", "AT_LEAST_ONCE", ["public"], 1, 6, 88, 0, 75),
    ("acme.orders.v1.Orders/Get", "acme.orders.v1", 12, "REQUEST_RESPONSE", False, True, "UNICAST", "AT_MOST_ONCE", ["public"], 1, 6, 21, 0, 75),
    ("acme.orders.v1.Orders/Watch", "acme.orders.v1", 12, "REQUEST_STREAM", True, True, "UNICAST", "AT_MOST_ONCE", ["public"], 1, 6, 9, 0, 75),
]
OP_KEYS = ["op", "contract", "revision", "pattern", "deprecated", "valid", "dispatch", "delivery", "expose",
           "liveGroups", "liveRegistrations", "inFlight", "queued", "credits"]
OPS = [dict(zip(OP_KEYS, o)) for o in OPS]

INVALID_REASONS = [
    {"rule": "ALO_REQUIRES_UNARY", "detail": "delivery AT_LEAST_ONCE needs a request-response op; Ledger/Post is stream-request. The cluster default delivery changed to AT_LEAST_ONCE after revision 2 was pushed."},
]

POLICY = [
    # (group, path, value, source)
    ("Routing", "dispatch", "UNICAST", "builtin"),
    ("Routing", "delivery", "AT_LEAST_ONCE", "op"),
    ("Routing", "group_selection", "TARGETED · target request.tenant_region == 'eu' ? 'invoicing-eu' : 'invoicing-us'", "op"),
    ("Routing", "collect", "ALL", "builtin"),
    ("Routing", "expose", "[public, internal]", "op"),
    ("Time", "timeout", "30s", "builtin"),
    ("Time", "attempt_timeout", "10s", "service"),
    ("Time", "wait_for_responder", "5s", "cluster"),
    ("Time", "progress_interval", "none", "builtin"),
    ("Time", "result_retention", "15m", "builtin"),
    ("Retries", "retry.max_attempts", "3", "service"),
    ("Retries", "retry.backoff", "200ms ×2.0, max 10s, FULL jitter", "builtin"),
    ("Retries", "retry.retry_on", "[OVERLOADED, APP_ERROR_RETRYABLE, RESPONDER_LOST]", "op"),
    ("Retries", "retry.prefer_different_responder", "true", "builtin"),
    ("Retries", "max_redeliveries", "3", "builtin"),
    ("Idempotency", "idempotency.key_field", "request_id", "op"),
    ("Idempotency", "idempotency.window", "24h", "op"),
    ("Idempotency", "idempotency.scope", "CLIENT", "builtin"),
    ("Idempotency", "idempotency.max_cached_result_bytes", "256KiB", "builtin"),
    ("Contract", "errors", "[TaxServiceBusy, CustomerBlocked]", "op"),
    ("Contract", "max_request_bytes", "1MiB", "builtin"),
    ("Contract", "max_response_bytes", "256KiB", "cluster"),
    ("Contract", "json_unknown_fields", "REJECT", "builtin"),
    ("Security", "authz.call", "client.labels.team in ['billing', 'checkout']", "cluster"),
    ("Security", "authz.serve", "client.id == 'invoice-svc'", "service"),
    ("Security", "authz.cancel", "auth.authz.default_cancel", "builtin"),
    ("Security", "encrypt_payloads", "true", "cluster"),
    ("Security", "inspectable", "true", "service"),
    ("Security", "log_payloads", "false", "builtin"),
    ("Security", "forward_token", "false", "builtin"),
    ("Capacity", "group_max_in_flight", "unlimited", "builtin"),
    ("Capacity", "quotas", "[tenant-rate 200/s exact]", "cluster"),
]
STREAM_POLICY = [
    ("stream.window_items", "64"), ("stream.window_bytes", "1MiB"), ("stream.max_item_bytes", "1MiB"),
    ("stream.max_items", "unlimited"), ("stream.idle_timeout", "5m"), ("stream.validate_items", "true"),
]
GROUP_MAX_IN_FLIGHT = [("invoicing-eu", "48", "group_override"), ("invoicing-us", "unlimited", "builtin")]
OP_GROUPS = [
    {"group": "invoicing-eu", "liveRegistrations": 4, "advertisedCredits": 0, "runningAttempts": 48, "capacity": 48, "queued": 37},
    {"group": "invoicing-us", "liveRegistrations": 2, "advertisedCredits": 12, "runningAttempts": 4, "capacity": 16, "queued": 0},
]

LAYERS = [
    ("builtin", "Built-in default", "Ostrel's own default"),
    ("cluster", "Cluster defaults", "op_policy in the cluster config"),
    ("service", "Service defaults", "(ostrel.service) option of the contract"),
    ("op", "Op options", "(ostrel.op) option of the rpc"),
    ("group_override", "Group override", "groups.overrides in the cluster config"),
]

# regId, clientId, nodeIdx, group, ops, capacity, credits, labels, sdk, lease_left_s
REGISTRATIONS = [
    ("r_0193a6c0-11aa-7b2c-8d3e-4f5a6b7c8d01", "invoice-svc", 0, "invoicing-eu", ["Invoices/Issue", "Invoices/Void", "Invoices/Get"], 12, 0, {"version": "2.8.1", "zone": "eu-west-1a", "pod": "invoice-svc-7c9f4-x2k8p"}, "ostrel-rust/1.4.2", 11),
    ("r_0193a6c0-22bb-7c3d-9e4f-5a6b7c8d9e02", "invoice-svc", 1, "invoicing-eu", ["Invoices/Issue", "Invoices/Void", "Invoices/Get"], 12, 0, {"version": "2.8.1", "zone": "eu-west-1b", "pod": "invoice-svc-7c9f4-m4q7z"}, "ostrel-rust/1.4.2", 14),
    ("r_0193a6c0-33cc-7d4e-af50-6b7c8d9eaf03", "invoice-svc", 2, "invoicing-eu", ["Invoices/Issue", "Invoices/Void", "Invoices/Get"], 12, 0, {"version": "2.8.1", "zone": "eu-west-1c", "pod": "invoice-svc-7c9f4-t9w3d"}, "ostrel-rust/1.4.2", 9),
    ("r_0193a6c0-44dd-7e5f-b061-7c8d9eafb004", "invoice-svc", 0, "invoicing-eu", ["Invoices/Issue", "Invoices/Void", "Invoices/Get"], 12, 0, {"version": "2.7.9", "zone": "eu-west-1a", "pod": "invoice-svc-5b2e8-k1r6n"}, "ostrel-rust/1.4.1", 3),
    ("r_0193a6c1-55ee-7f60-c172-8d9eafb0c105", "invoice-svc", 1, "invoicing-us", ["Invoices/Issue", "Invoices/Void", "Invoices/Get", "Payments/Capture"], 8, 5, {"version": "2.8.1", "zone": "us-east-1a", "pod": "invoice-svc-us-6d1a2-p8v2c"}, "ostrel-rust/1.4.2", 13),
    ("r_0193a6c1-66ff-7071-d283-9eafb0c1d206", "invoice-svc", 2, "invoicing-us", ["Invoices/Issue", "Invoices/Void", "Invoices/Get", "Payments/Capture"], 8, 7, {"version": "2.8.1", "zone": "us-east-1b", "pod": "invoice-svc-us-6d1a2-h3n5x"}, "ostrel-rust/1.4.2", 12),
    ("r_0193a6c2-7a01-7182-e394-afb0c1d2e307", "orders-svc", 0, "orders", ["Orders/Create", "Orders/Get", "Orders/Cancel", "Orders/Watch"], 32, 14, {"version": "5.2.0", "zone": "eu-west-1a", "pod": "orders-svc-84c1f-a7d2k"}, "ostrel-ts/1.4.2", 12),
    ("r_0193a6c2-8b12-7293-f4a5-b0c1d2e3f408", "orders-svc", 0, "orders", ["Orders/Create", "Orders/Get", "Orders/Cancel", "Orders/Watch"], 32, 11, {"version": "5.2.0", "zone": "eu-west-1b", "pod": "orders-svc-84c1f-c2x9m"}, "ostrel-ts/1.4.2", 10),
    ("r_0193a6c2-9c23-73a4-05b6-c1d2e3f40509", "orders-svc", 1, "orders", ["Orders/Create", "Orders/Get", "Orders/Cancel", "Orders/Watch"], 32, 13, {"version": "5.2.0", "zone": "eu-west-1c", "pod": "orders-svc-84c1f-e5h1q"}, "ostrel-ts/1.4.2", 13),
    ("r_0193a6c2-ad34-74b5-16c7-d2e3f405160a", "orders-svc", 1, "orders", ["Orders/Create", "Orders/Get", "Orders/Cancel", "Orders/Watch"], 32, 12, {"version": "5.2.0", "zone": "eu-west-1a", "pod": "orders-svc-84c1f-g8j4s"}, "ostrel-ts/1.4.2", 8),
    ("r_0193a6c2-be45-75c6-27d8-e3f40516270b", "orders-svc", 2, "orders", ["Orders/Create", "Orders/Get", "Orders/Cancel", "Orders/Watch"], 32, 15, {"version": "5.2.0", "zone": "eu-west-1b", "pod": "orders-svc-84c1f-k3l7u"}, "ostrel-ts/1.4.2", 14),
    ("r_0193a6c2-cf56-76d7-38e9-f40516273c0c", "orders-svc", 2, "orders", ["Orders/Create", "Orders/Get", "Orders/Cancel", "Orders/Watch"], 32, 10, {"version": "5.1.4", "zone": "eu-west-1c", "pod": "orders-svc-71b0d-n6p2w"}, "ostrel-ts/1.4.1", 11),
    ("r_0193a6c3-d067-77e8-49fa-0516273d4d0d", "stock-svc", 0, "stock-eu", ["Stock/Reserve", "Stock/Release", "Stock/Recount"], 16, 11, {"version": "3.0.2", "zone": "eu-west-1a", "pod": "stock-eu-5f7a3-q1z8b"}, "ostrel-rust/1.4.2", 12),
    ("r_0193a6c3-e178-78f9-5a0b-16273d4e5e0e", "stock-svc", 1, "stock-eu", ["Stock/Reserve", "Stock/Release", "Stock/Recount"], 16, 9, {"version": "3.0.2", "zone": "eu-west-1b", "pod": "stock-eu-5f7a3-r4c6d"}, "ostrel-rust/1.4.2", 10),
    ("r_0193a6c3-f289-790a-6b1c-273d4e5f6f0f", "stock-svc", 2, "stock-us", ["Stock/Reserve", "Stock/Release", "Stock/Recount"], 16, 6, {"version": "3.0.2", "zone": "us-east-1a", "pod": "stock-us-2e9c1-s7f3g"}, "ostrel-rust/1.4.2", 13),
    ("r_0193a6c3-039a-7a1b-7c2d-3d4e5f607010", "stock-svc", 1, "stock-us", ["Stock/Reserve", "Stock/Release", "Stock/Recount"], 16, 3, {"version": "3.0.2", "zone": "us-east-1b", "pod": "stock-us-2e9c1-u2h8j"}, "ostrel-rust/1.4.2", 9),
    ("r_0193a6c3-14ab-7b2c-8d3e-4e5f60718111", "stock-svc", 0, "stock-apac", ["Stock/Reserve", "Stock/Release", "Stock/Recount"], 16, 2, {"version": "3.0.1", "zone": "ap-southeast-1a", "pod": "stock-apac-9a4b7-w5k1l"}, "ostrel-rust/1.4.1", 7),
    ("r_0193a6c4-25bc-7c3d-9e4f-5f6071829212", "notify-svc", 1, "mailer", ["Mailer/Send", "Push/Fanout"], 16, 12, {"version": "1.12.0", "zone": "eu-west-1a", "pod": "notify-svc-3c8d2-y9m4n"}, "ostrel-ts/1.4.2", 12),
    ("r_0193a6c4-36cd-7d4e-af50-6071829a3313", "notify-svc", 2, "mailer", ["Mailer/Send", "Push/Fanout"], 16, 9, {"version": "1.12.0", "zone": "eu-west-1b", "pod": "notify-svc-3c8d2-z2p7q"}, "ostrel-ts/1.4.2", 11),
]
REG_KEYS = ["regId", "clientId", "node", "group", "ops", "capacity", "advertisedCredits", "labels", "sdk", "leaseLeft"]
REGISTRATIONS = [dict(zip(REG_KEYS, r)) for r in REGISTRATIONS]

GROUPS = [
    {"group": "invoicing-eu", "contract": "acme.billing.v1", "regs": 4, "capacity": 48, "credits": 0, "running": 48, "queued": 37, "trend": [11, 9, 7, 6, 4, 3, 2, 1, 0, 0, 0, 0]},
    {"group": "invoicing-us", "contract": "acme.billing.v1", "regs": 2, "capacity": 16, "credits": 12, "running": 4, "queued": 0, "trend": [13, 12, 12, 13, 12, 11, 12, 12, 13, 12, 12, 12]},
    {"group": "orders", "contract": "acme.orders.v1", "regs": 6, "capacity": 192, "credits": 75, "running": 117, "queued": 0, "trend": [92, 90, 88, 85, 84, 81, 80, 79, 77, 76, 76, 75]},
    {"group": "stock-eu", "contract": "acme.inventory.v1", "regs": 2, "capacity": 32, "credits": 20, "running": 12, "queued": 0, "trend": [24, 23, 23, 22, 22, 21, 21, 21, 20, 20, 20, 20]},
    {"group": "stock-us", "contract": "acme.inventory.v1", "regs": 2, "capacity": 32, "credits": 9, "running": 9, "queued": 1, "trend": [14, 13, 13, 12, 12, 11, 11, 10, 10, 9, 9, 9]},
    {"group": "stock-apac", "contract": "acme.inventory.v1", "regs": 1, "capacity": 16, "credits": 2, "running": 4, "queued": 0, "trend": [5, 5, 4, 4, 4, 3, 3, 3, 2, 2, 2, 2]},
    {"group": "mailer", "contract": "acme.notify.v1", "regs": 2, "capacity": 32, "credits": 21, "running": 11, "queued": 0, "trend": [22, 22, 21, 23, 22, 21, 21, 22, 21, 21, 21, 21]},
]

# callId, op, state, tenant, scope, clientId, admitted_s_ago, deadline_in_s, outcome(code, executed, attempts, extra)
CALLS = [
    ("c_0193a7e2-5f1c-7d42-b8e0-6c2f9a14d3b7", "acme.orders.v1.Orders/Create", "RUNNING", "acme-eu", "checkout", "checkout-web", 16, 14, None, "call.html"),
    ("c_0193a7e2-6a21-7e53-c9f1-7d3a0b25e4c8", "acme.billing.v1.Invoices/Issue", "QUEUED", "acme-eu", "billing", "billing-cron", 4, 26, None, None),
    ("c_0193a7e2-6b32-7f64-da02-8e4b1c36f5d9", "acme.billing.v1.Invoices/Issue", "QUEUED", "acme-eu", "billing", "checkout-web", 9, 21, None, None),
    ("c_0193a7e2-6c43-7075-eb13-9f5c2d4706ea", "acme.billing.v1.Invoices/Issue", "BACKOFF", "acme-eu", "billing", "billing-cron", 13, 17, None, None),
    ("c_0193a7e2-6d54-7186-fc24-a06d3e5817fb", "acme.billing.v1.Invoices/Issue", "COMPLETED", "acme-eu", "billing", "billing-cron", 41, -11, ("OVERLOADED", "NO", 3, None), None),
    ("c_0193a7e2-4a90-7c11-9d3e-2f8b7a6c5d40", "acme.billing.v1.Invoices/Issue", "COMPLETED", "acme-us", "billing", "checkout-web", 64, -34, ("OK", "YES", 2, None), "call-done.html"),
    ("c_0193a7e2-7e65-7297-0d35-b17e4f69280c", "acme.inventory.v1.Stock/Recount", "RUNNING", "acme-ops", "ops", "stock-admin", 22, 98, None, None),
    ("c_0193a7e2-7f76-73a8-1e46-c28f507a391d", "acme.inventory.v1.Stock/Reserve", "WAITING", "acme-apac", "checkout", "checkout-web", 2, 28, None, None),
    ("c_0193a7e2-8087-74b9-2f57-d390618b4a2e", "acme.orders.v1.Orders/Watch", "RUNNING", "acme-eu", "portal", "partner-portal", 312, 288, None, None),
    ("c_0193a7e2-8198-75ca-3068-e4a1729c5b3f", "acme.orders.v1.Orders/Get", "COMPLETED", "acme-eu", "checkout", "checkout-web", 70, -40, ("OK", "YES", 1, None), None),
    ("c_0193a7e2-82a9-76db-4179-f5b283ad6c40", "acme.notify.v1.Mailer/Send", "COMPLETED", "acme-us", "notify", "orders-svc", 95, -65, ("APP_ERROR", "YES", 1, "acme.notify.v1.AddressRejected"), None),
    ("c_0193a7e2-83ba-77ec-528a-06c394be7d51", "acme.orders.v1.Orders/Cancel", "COMPLETED", "acme-eu", "checkout", "checkout-web", 140, -110, ("CANCELLED", "NO", 1, "by control:j.lindqvist"), None),
    ("c_0193a7e2-84cb-78fd-639b-17d4a5cf8e62", "acme.billing.v1.Payments/Capture", "COMPLETED", "acme-us", "billing", "checkout-web", 190, -160, ("DEADLINE_EXCEEDED", "UNKNOWN", 1, "ATTEMPT_TIMEOUT"), None),
    ("c_0193a7e2-85dc-790e-74ac-28e5b6d09f73", "acme.billing.v1.Payments/Capture", "COMPLETED", "acme-us", "billing", "checkout-web", 260, -230, ("RESPONDER_FAILED", "UNKNOWN", 1, "INVALID_RESPONSE"), None),
]
CALL_KEYS = ["callId", "op", "state", "tenant", "scope", "clientId", "admitted", "deadlineIn", "outcome", "href"]
CALLS = [dict(zip(CALL_KEYS, c)) for c in CALLS]

CALL_RUNNING = {
    "callId": CALLS[0]["callId"], "op": "acme.orders.v1.Orders/Create", "contract": "acme.orders.v1", "revision": 12,
    "contentHash": CONTRACTS[1]["contentHash"], "exchangePattern": "REQUEST_RESPONSE", "state": "RUNNING",
    "tenant": "acme-eu", "scope": "checkout", "clientId": "checkout-web", "userSubject": "u_51f0e2", "userIssuer": "https://id.acme.example",
    "idempotencyKey": "ord-2026-12-16-88412", "traceId": "4bf92f3577b34da6a3ce929d0e0e4736", "callerNode": "ostrel-1",
    "stopGrace": "5s", "admitted": 16, "deadlineIn": 14, "progress": 60, "progressAt": 3,
    "delivery": "AT_LEAST_ONCE", "group": "orders",
    "attempts": [
        {"n": 1, "kind": "first dispatch", "start": 16, "end": 8.2, "outcome": "RESPONDER_LOST", "executed": "UNKNOWN",
         "reg": "r_0193a6c2-cf56-76d7-38e9-f40516273c0c", "pod": "orders-svc-71b0d-n6p2w", "node": "ostrel-2",
         "note": "lease expired: the Responder went silent (pod evicted)"},
        {"n": 2, "kind": "redelivery 1 of 3", "start": 8.0, "end": None, "outcome": None, "executed": None,
         "reg": "r_0193a6c2-9c23-73a4-05b6-c1d2e3f40509", "pod": "orders-svc-84c1f-e5h1q", "node": "ostrel-1",
         "note": "claimed 8.0 s ago; progress 60 % reported 3 s ago"},
    ],
}

CALL_DONE = {
    "callId": CALLS[5]["callId"], "op": "acme.billing.v1.Invoices/Issue", "contract": "acme.billing.v1", "revision": 7,
    "state": "COMPLETED", "tenant": "acme-us", "scope": "billing", "clientId": "checkout-web",
    "idempotencyKey": "4f1d2c8e-7b3a-4e69-9c10-5a2b8d6e3f71", "traceId": "0af7651916cd43dd8448eb211c80319c",
    "callerNode": "ostrel-0", "admitted": 64, "ended": 61.3, "pinnedGroup": "invoicing-us",
    "attempts": [
        {"n": 1, "kind": "first dispatch", "start": 64, "end": 63.4, "outcome": "APP_ERROR", "executed": "NO",
         "appError": "acme.billing.v1.TaxServiceBusy (retryable)", "reg": "r_0193a6c1-55ee-7f60-c172-8d9eafb0c105",
         "pod": "invoice-svc-us-6d1a2-p8v2c", "node": "ostrel-1", "note": "retry 1 scheduled after 1.84 s backoff"},
        {"n": 2, "kind": "retry 1", "start": 61.5, "end": 61.3, "outcome": "OK", "executed": "YES",
         "reg": "r_0193a6c1-66ff-7071-d283-9eafb0c1d206", "pod": "invoice-svc-us-6d1a2-h3n5x", "node": "ostrel-2",
         "note": "a different Responder, as prefer_different_responder asks"},
    ],
}

CLIENTS = [
    {"clientId": "billing-cron", "enabled": True, "labels": {"team": "billing"}, "methods": ["federation:k8s"]},
    {"clientId": "checkout-web", "enabled": True, "labels": {"team": "checkout", "tier": "edge"}, "methods": ["client_secret", "federation:k8s"]},
    {"clientId": "invoice-svc", "enabled": True, "labels": {"team": "billing"}, "methods": ["federation:k8s"]},
    {"clientId": "notify-svc", "enabled": True, "labels": {"team": "platform"}, "methods": ["federation:k8s"]},
    {"clientId": "orders-svc", "enabled": True, "labels": {"team": "orders"}, "methods": ["federation:k8s"]},
    {"clientId": "partner-portal", "enabled": False, "labels": {"team": "partners", "tier": "external"}, "methods": ["client_secret"]},
    {"clientId": "stock-admin", "enabled": True, "labels": {"team": "inventory"}, "methods": ["client_secret"]},
    {"clientId": "stock-svc", "enabled": True, "labels": {"team": "inventory"}, "methods": ["federation:k8s"]},
]

AUDIT = [
    {"id": "a_0193a7e2-9001", "at": 140, "surface": "ui", "subject": "j.lindqvist", "ip": "10.42.7.19", "action": "call.cancelled",
     "target": CALLS[11]["callId"], "details": {"reason": "customer asked to stop a duplicate order (ticket OPS-4471)"}, "outcome": "accepted", "trace": "9c2e41d07b5a4f36a1e8d2c3b4f5a6e7"},
    {"id": "a_0193a7e2-8f00", "at": 980, "surface": "cli", "subject": "mara.okafor", "ip": "10.42.3.4", "action": "registration.force_removed",
     "target": "r_0193a6c0-0f99-7a1b-8c2d-3e4f5a6b7c00", "details": {"clientId": "invoice-svc", "group": "invoicing-eu"}, "outcome": "accepted", "trace": "1f3a5c7e9b2d4f6a8c0e2b4d6f8a0c2e"},
    {"id": "a_0193a7e2-8e10", "at": 2950, "surface": "ui", "subject": "k.osei", "ip": "10.42.9.88", "action": "control.denied",
     "target": "GET /api/v1/config", "details": {"role": "operator", "needs": "admin"}, "outcome": "denied", "trace": "2a4c6e8f0b1d3f5a7c9e1b3d5f7a9c1e"},
    {"id": "a_0193a7e2-8d20", "at": 7260, "surface": "cli", "subject": "p.santos", "ip": "10.42.1.51", "action": "contract.pushed",
     "target": "acme.billing.v1", "details": {"revision": "7", "force": "true", "breaking": "FIELD_DELETED acme.billing.v1.Invoice.legacy_ref"}, "outcome": "accepted", "trace": "3b5d7f9a1c3e5b7d9f1a3c5e7b9d1f3a"},
    {"id": "a_0193a7e2-8c30", "at": 9400, "surface": "ui", "subject": "p.santos", "ip": "10.42.1.51", "action": "payload.viewed",
     "target": CALLS[5]["callId"] + " · request", "details": {"op": "acme.billing.v1.Invoices/Issue"}, "outcome": "accepted", "trace": "4c6e8a0b2d4f6a8c0e2b4d6f8a0c2e4b"},
    {"id": "a_0193a7e2-8b40", "at": 14100, "surface": "cli", "subject": "mara.okafor", "ip": "10.42.3.4", "action": "call.bulk_cancelled",
     "target": "op=acme.inventory.v1.Stock/Recount state=NON_TERMINAL", "details": {"count": "212", "more": "false", "reason": "recount storm after cache flush"}, "outcome": "accepted", "trace": "5d7f9b1c3e5a7c9e1b3d5f7a9c1e3b5d"},
    {"id": "a_0193a7e2-8a50", "at": 15200, "surface": "ui", "subject": "j.lindqvist", "ip": "10.42.7.19", "action": "call.cancelled",
     "target": "c_0193a7d0-11f2-7a33-8b44-9c55d66e7f80", "details": {"reason": "stuck behind a lost Responder"}, "outcome": "unconfirmed", "trace": "6e8a0c2d4f6b8d0f2a4c6e8b0d2f4a6c"},
    {"id": "a_0193a7e2-8960", "at": 86400 + 3000, "surface": "cli", "subject": "j.lindqvist", "ip": "10.42.7.19", "action": "contract.deleted",
     "target": "acme.legacy.v1", "details": {"refused": "409", "ops": "acme.legacy.v1.Ledger/Post"}, "outcome": "denied", "trace": "7f9b1d3e5a7c9f1b3d5f7a9c1e3b5d7f"},
]

CONFIG = """{
  "audit": { "retention": "30d" },
  "auth": {
    "control": {
      "cli": { "client_id": "ostrel-ctl", "issuer": "https://id.acme.example", "scopes": ["openid", "ostrel.control"] },
      "roles": { "admin": ["p.santos"], "operator": ["mara.okafor", "j.lindqvist"], "viewer": ["*@acme.example"] }
    },
    "signing": { "key_file": "/etc/ostrel/keys/signing.pem" }
  },
  "backend": {
    "kind": "redis",
    "redis": {
      "command_timeout": "2s", "key_prefix": "ostrel:prod:", "mode": "sentinel",
      "password_env": "OSTREL_REDIS_PASSWORD", "pool_size": 16, "pubsub_connections": 1,
      "sentinel": { "master_name": "ostrel", "nodes": ["redis-sentinel-0:26379", "redis-sentinel-1:26379", "redis-sentinel-2:26379"] }
    }
  },
  "caps": { "max_retry_attempts": 5, "max_timeout": "10m" },
  "groups": { "overrides": [ { "group": "invoicing-eu", "group_max_in_flight": 48, "ops": ["acme.billing.v1.*"] } ] },
  "housekeeping": { "claim_grace": "250ms" },
  "listeners": [
    { "bind": "0.0.0.0:8443", "expose": ["public"], "kind": "grpc", "name": "public-grpc", "tls": { "cert_file": "/etc/ostrel/tls/tls.crt", "key_file": "/etc/ostrel/tls/tls.key" } },
    { "bind": "0.0.0.0:8080", "expose": ["public"], "kind": "http", "name": "public-http" },
    { "bind": "0.0.0.0:9443", "expose": ["internal"], "kind": "grpc", "name": "internal-grpc" }
  ],
  "op_policy": { "delivery": "AT_LEAST_ONCE", "encrypt_payloads": true, "max_response_bytes": "256KiB", "wait_for_responder": "5s" }
}"""
CONFIG_HASH = "sha256:b41c7e2a95d03f6e18a7c4b2d9e05f3a6c18b7d2e4f90a3b5c6d7e8f1a2b3c4d"

DEDUP = {"op": "acme.billing.v1.Invoices/Issue", "scope": "billing", "key": "4f1d2c8e-7b3a-4e69-9c10-5a2b8d6e3f71",
         "callId": CALLS[5]["callId"], "state": "COMPLETED", "cached": True, "admitted": 64, "expiresIn": 86400 - 64}
