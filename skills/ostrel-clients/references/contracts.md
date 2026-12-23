# Contracts: the annotated walkthrough and every `ostrel.op` option

A contract is a plain protobuf package ending in a major version (`acme.orders.v1`). Operations (**ops**) are ordinary `service`/`rpc` declarations; everything Ostrel enforces about an op (timeouts, delivery, retries, idempotency, authorization, quotas, streams) is declared on it with the `ostrel.op` option. For the normative text fetch `docs/spec/08-contracts-idl.md` and `docs/spec/10-op-policy.md` from github.com/naharoo/ostrel at the tag matching the deployed version (see the pinned tag note in `SKILL.md`).

## Contents

- [The annotated contract](#the-annotated-contract)
- [Identities and exchange patterns](#identities-and-exchange-patterns)
- [The policy ladder and what a Caller may tighten](#the-policy-ladder-and-what-a-caller-may-tighten)
- [All 25 `OpOptions` fields](#all-25-opoptions-fields)
- [Sub-messages](#sub-messages)
- [CEL: where it runs and what it sees](#cel-where-it-runs-and-what-it-sees)
- [Declared errors end to end](#declared-errors-end-to-end)
- [Outcomes and `executed`](#outcomes-and-executed)
- [Combinations the registry refuses](#combinations-the-registry-refuses)

## The annotated contract

Import `ostrel/options.proto` (see `SKILL.md` for where to get it; the file is the authority for field names and numbers). A duration is a string in the config grammar: components `<digits><unit>` with units `d h m s ms`, largest first, each at most once: `"30s"`, `"1h30m"`, `"250ms"`. No fractions, signs or spaces.

```proto
syntax = "proto3";
package acme.orders.v1;

import "ostrel/options.proto";

service Orders {
  // service_defaults applies to every op of the service unless the op sets the field itself.
  option (ostrel.service_defaults) = {
    timeout: "30s"
    // Who may SERVE (register as a Responder for) these ops.
    authz: { serve: "client.labels.team == 'orders'" }
  };

  // A write: delivered at least once, deduplicated by order id, retried on transient failures,
  // with typed business errors.
  rpc Create(CreateOrderRequest) returns (CreateOrderResponse) {
    option (ostrel.op) = {
      delivery: AT_LEAST_ONCE                       // default AT_MOST_ONCE
      idempotency: {
        key_field: "order_id"                       // dotted path to a scalar request field
        window: "24h"                               // how long a duplicate joins the original call
        scope: "tenant"                             // CEL over identity only; two tenants never collide
      }
      retry: {
        max_attempts: 3                             // total attempts including the first
        backoff: { initial: "200ms" multiplier: 2.0 max: "10s" jitter: FULL }
        retry_on: [NO_RESPONDERS, OVERLOADED, APP_ERROR_RETRYABLE, RESPONDER_LOST]
      }
      errors: ["OrderAlreadyExists", "InsufficientStock"]   // declared errors: message types
      authz: { call: "'orders.write' in user.scopes && user.tenant == request.tenant_id" }
      expose: ["internal", "public"]                // visibility labels
    };
  }

  // A long job: Callers attach, detach and watch progress.
  rpc Export(ExportRequest) returns (ExportResponse) {
    option (ostrel.op) = { timeout: "45m" progress_interval: "60s" expose: ["public"] };
  }

  // A stream of items to the Caller, with credit-based flow control.
  rpc Watch(WatchRequest) returns (stream OrderEvent) {
    option (ostrel.op) = {
      timeout: "4h"
      stream: { window_items: 128 idle_timeout: "10m" }
    };
  }

  // A Broadcast: one Responder in every group is invoked; the Collect Policy decides the call.
  rpc QuoteAll(QuoteRequest) returns (QuoteResponse) {
    option (ostrel.op) = {
      dispatch: BROADCAST
      collect: { policy: QUORUM quorum: 2 }
      timeout: "5s"
    };
  }
}

message CreateOrderRequest { string order_id = 1; string tenant_id = 2; repeated Item items = 3; }
message CreateOrderResponse { string order_id = 1; }
message OrderAlreadyExists { string order_id = 1; }
message InsufficientStock { string sku = 1; int32 available = 2; }
```

What to notice:

- The exchange pattern is derived from `stream`; nothing to configure.
- A declared error name in `errors` is resolved first relative to the op's package, then as a fully-qualified name.
- `option deprecated = true;` on an rpc or service deprecates it (Callers see a deprecation signal; SDKs warn once per op per process).
- **Authorization is deny by default**: an op with no `authz.call` falls back to the cluster's `auth.authz.default_call` (default `"false"`), and `authz.serve` falls back to `default_serve` (default deny). A contract that forgets `authz` is not callable or servable on a cluster with the defaults (`ostrel dev` allows both). Ask the operator what the cluster defaults are.

## Identities and exchange patterns

- **OpId** = `<package>.<Service>/<Method>`, case-sensitive: `acme.orders.v1.Orders/Create`.
- The package must end in `v[1-9][0-9]*` optionally followed by `alpha|beta` and a number (`acme.orders.v2beta1`).
- Pattern: no `stream` is `REQUEST_RESPONSE`; `returns (stream X)` is `REQUEST_STREAM`; `(stream X) returns (Y)` is `STREAM_REQUEST`; both is `CHANNEL`.
- Only files of the pushed package may declare services that become ops; services in dependency files are ignored.
- A breaking change needs a new package (`v2`), an unrelated contract served side by side.

## The policy ladder and what a Caller may tighten

A field's effective value is resolved bottom-up through these layers, each overriding the one before:

1. built-in defaults
2. cluster defaults (`defaults.op_policy` in the cluster config, the operator's)
3. `(ostrel.service_defaults)` on the service
4. the op's `(ostrel.op)`
5. group overrides (cluster config, e.g. `group_max_in_flight` per group)
6. Caller tightening

A layer sets or overrides a field; it never unsets one. Once the cluster or `service_defaults` sets a field every op below inherits it and cannot clear it; an empty list in a lower layer means "not set here". Put a setting that does not suit every op of a service on the rpcs that need it (idempotency in `service_defaults` makes every streaming rpc of the service break `IDEMPOTENCY_REQUIRES_UNARY`).

**Caps.** The operator's `caps` bound many fields (`max_timeout`, `max_attempt_timeout`, `max_wait_for_responder`, `max_retry_attempts`, `max_dedup_window`, `max_cached_result_bytes`, `max_redeliveries`, `max_stream_window_items`, `max_stream_window_bytes`, `max_item_bytes`, `max_idle_timeout`, `max_request_bytes`, `max_response_bytes`, `max_result_retention`, `max_group_max_in_flight`). A contract that exceeds a cap is refused at check/push (the error path names the field), so the cluster's caps decide how large a value can be: `ostrel contract check` against the real cluster tells you.

**Caller tightening** (SDK call options, HTTP headers): only these, and only towards stricter:

| Caller option | Rule |
|---|---|
| `timeout` | `min(caller, policy.timeout)` in whole milliseconds; zero, negative, or under a millisecond is `REJECTED/INVALID_ARGUMENT` |
| `wait_for_responder` | `min(caller, policy)` |
| `max_attempts` | `min(caller, policy.retry.max_attempts)`, at least 1 |
| `target_group` | only when `group_selection.mode` is `TARGETED`; if the op also has a `target` expression the value must equal the computed group |
| `idempotency_key` | required for `key_header` mode; ignored (warning) for `key_field` |

A looser value is clamped silently; the effective values come back in the `Accepted` frame. A Caller can never loosen a timeout, add attempts, change delivery or dispatch, or bypass authorization.

## All 25 `OpOptions` fields

All optional; absence means inherit. Built-in defaults in the second column.

| # | Field | Type | Default | Meaning and interactions |
|---|---|---|---|---|
| 1 | `dispatch` | `UNICAST` / `BROADCAST` | `UNICAST` | UNICAST: one Responder of one group serves the call. BROADCAST: one invocation per group, a branch each; needs `REQUEST_RESPONSE` (`BROADCAST_REQUIRES_UNARY`); the Collect Policy decides the call. A Caller cannot change it. |
| 2 | `delivery` | `AT_MOST_ONCE` / `AT_LEAST_ONCE` | `AT_MOST_ONCE` | AT_MOST_ONCE never redelivers an attempt a Responder may have started. AT_LEAST_ONCE redelivers when the Responder is lost, so the Handler must be idempotent: it needs `REQUEST_RESPONSE` (`ALO_REQUIRES_UNARY`) and an `idempotency` source (`ALO_REQUIRES_IDEMPOTENCY`); streaming ops must be AT_MOST_ONCE (`STREAM_ALO`). |
| 3 | `timeout` | duration | `30s` | Overall deadline: admission plus timeout. Capped by `max_timeout`. Callers may shorten only. Long timeouts are fine; calls survive node restarts. |
| 4 | `attempt_timeout` | duration | none | Per-attempt limit; must be at most `timeout` (`ATTEMPT_TIMEOUT`). On expiry the attempt ends `DEADLINE_EXCEEDED` with detail `ATTEMPT_TIMEOUT` (executed `UNKNOWN`), and the retry rules apply (`retry_on: ATTEMPT_TIMEOUT` is for AT_LEAST_ONCE only). |
| 5 | `wait_for_responder` | duration | `0` | How long a call waits for a live Responder or free capacity before `NO_RESPONDERS` / `OVERLOADED`. Must be below `timeout` (`WAIT_LT_TIMEOUT`). Callers may shorten. Set it above zero to ride out a Responder rollout. |
| 6 | `idempotency` | `Idempotency` | none | Makes the op idempotent: duplicates within the window join the original call. See below. REQUEST_RESPONSE only (`IDEMPOTENCY_REQUIRES_UNARY`). The key source (`key_field` / `key_header`) is per-op only; `window`, `scope` and `max_cached_result_bytes` may come from cluster or service defaults. |
| 7 | `retry` | `Retry` | 1 attempt | Policy-driven retries inside Ostrel; the Caller sees one await. See below. REQUEST_RESPONSE only. |
| 8 | `max_redeliveries` | uint32 | `3` | How many times an AT_LEAST_ONCE call is redelivered after `RESPONDER_LOST` before ordinary retry rules apply. Redeliveries never consume `retry.max_attempts`. On an AT_MOST_ONCE op it only warns (`REDELIVERIES_ALO_ONLY`). Capped. |
| 9 | `errors` | repeated string | `[]` | Declared application errors: message type names the Handler may return; they reach the Caller typed. Must resolve and not repeat (`ERRORS_RESOLVE`). Per-op only. |
| 10 | `authz` | `Authz` | cluster defaults (deny) | CEL strings `call`, `serve`, `cancel`; see [CEL](#cel-where-it-runs-and-what-it-sees). A runtime evaluation error is a deny. |
| 11 | `expose` | repeated string | `["internal"]` | Visibility labels. A listener serves the labels in its own `expose` list; a call for an op sharing no label with the listener is `REJECTED/NOT_FOUND`. A push is refused (`NOT_SERVABLE`) if some label has no listener that supports the op's pattern, or no listener at all serves it. Put `public` only on ops browsers or partners should reach. |
| 12 | `group_selection` | `GroupSelection` | `ANY` | UNICAST only (`GROUP_SELECTION_UNICAST_ONLY`). `ANY`: random among groups with live Responders and free credits. `PREFERRED`: first live group in the ordered `preferred` list (`PREFERRED_NEEDS_GROUPS`); unlisted groups are never used. `TARGETED`: the group is the value of the CEL `target`, or else the Caller's `target_group` (required). `target` only with TARGETED (`TARGET_ONLY_TARGETED`). Re-run on every retry of a unicast call. `prefer_instance_labels` + `prefer_instance_wait` (default 2 s, above 0 and at most 1 m): a unicast call prefers a registration carrying those labels and falls back to any after the wait. Group names match `^[a-z0-9][a-z0-9._-]{0,62}$`. |
| 13 | `collect` | `Collect` | `ALL` | The Collect Policy of a Broadcast: `ALL` (every branch ends), `FIRST_OK` (decided by the first OK), `QUORUM` (decided once `quorum` branches are OK; `quorum >= 1`, `QUORUM_VALUE`). A non-`ALL` policy needs BROADCAST (`COLLECT_BROADCAST_ONLY`). A quorum larger than the number of branches ends `INCOMPLETE`. |
| 14 | `stream` | `StreamOptions` | see below | Flow control for streaming ops; on a REQUEST_RESPONSE op only a warning (`STREAM_OPTIONS_STREAMING_ONLY`). |
| 15 | `progress_interval` | duration | none | The Handler must report progress at least this often or the attempt ends `RESPONDER_FAILED` (`PROGRESS_TIMEOUT`). At least `5s` and below `timeout` (`PROGRESS_INTERVAL`). SDKs send reports at once but coalesce to at most one per second. |
| 16 | `quotas` | repeated `Quota` | `[]` | Op-specific Caller quotas, stacking with matching cluster quotas; a name must be unique in the op, and an op quota named like a cluster quota that covers the op only warns (`QUOTA_NAME_CLUSTER`) and rejects the call. A throttled call ends `THROTTLED` with `retry_after`. |
| 17 | `max_request_bytes` | uint64 | 1 MiB | Request size cap, bounded by the cluster cap; over it is `REJECTED/PAYLOAD_TOO_LARGE`. Over HTTP, `http.max_body_bytes` also applies (the smaller wins). |
| 18 | `max_response_bytes` | uint64 | 1 MiB | Response size cap; same rules. |
| 19 | `group_max_in_flight` | uint32 | unlimited | Concurrent attempts per group; the cluster may override per group; bounded by `max_group_max_in_flight` when set. Excess calls queue then `OVERLOADED`. |
| 20 | `result_retention` | duration | `15m` | How long a finished call stays attachable (its result readable by `attach` / `GET /v1/calls/{id}`). After it: `RESULT_EXPIRED`. Capped. |
| 21 | `encrypt_payloads` | bool | `false` | Encrypt request and response at rest in the Backend. Needs a payload-encryption provider configured on the cluster, otherwise the op is INVALID (`ENCRYPTION_WITHOUT_PROVIDER`) and calls end `REJECTED/POLICY_INVALID`. |
| 22 | `inspectable` | bool | `false` | Lets an admin read the decrypted payload of a call through the control plane (audited). |
| 23 | `log_payloads` | bool | `false` | Logs request and response (cut to 4 KiB) at DEBUG level only; DEBUG is node-wide. Do not set it on ops carrying personal data without the operator's say. |
| 24 | `json_unknown_fields` | `REJECT` / `IGNORE` | `REJECT` | HTTP edge only: unknown JSON keys in a request are `REJECTED/INVALID_ARGUMENT` unless `IGNORE`. Protobuf payloads always pass unknown fields through. |
| 25 | `forward_token` | bool | `false` | Send the Caller's raw on-behalf-of user JWT to the Responder (`ctx` forwarded token); stored in the call record (encrypted if payload encryption is on) and deleted when the call ends. Warns when no encryption provider exists (`FORWARD_TOKEN_UNENCRYPTED`). Raw client tokens are never forwarded. |

### `StreamOptions` defaults

| Field | Default | Rule |
|---|---|---|
| `window_items` | 64 | at least 1 for a streaming op (`STREAM_WINDOW_ITEMS`); capped by `max_stream_window_items` |
| `window_bytes` | 1 MiB | at least `max_item_bytes` and at least 1 (`STREAM_WINDOW_BYTES`); capped |
| `max_item_bytes` | 1 MiB | capped by `max_item_bytes` |
| `max_items` | unlimited | the stream ends after this many items |
| `idle_timeout` | `5m` | a stream with no item in either direction this long ends `DEADLINE_EXCEEDED` (`IDLE_TIMEOUT`); capped |
| `validate_items` | `true` | items are validated against the schema |

Streams never retry (`RETRY_STREAMS`: a streaming op with `max_attempts` above 1 is refused; one inherited from cluster or service is ignored), have no idempotency, are AT_MOST_ONCE, and do not survive a broken connection (`STREAM_INTERRUPTED`; a new call starts a new stream).

## Sub-messages

**`Idempotency`**: exactly one `source`, plus options.

| Field | Meaning |
|---|---|
| `key_field` | dotted path to a scalar request field (`order_id`, `meta.request_id`): a `string`, `bytes` or integer, not repeated, not a map (`IDEMPOTENCY_FIELD`). Strings and bytes must be non-empty; an integer declared `optional` must be present, otherwise any value (0 included). Missing is `REJECTED/INVALID_ARGUMENT`, and the generated stub refuses to send such a request. A key supplied out-of-band is ignored. |
| `key_header: true` | the Caller supplies the key out-of-band (gRPC call header, HTTP `Idempotency-Key`). Required for AT_LEAST_ONCE: the SDK stubs auto-generate a UUIDv4 per logical call (reused on SDK resubmission) when the application gives none. Optional for AT_MOST_ONCE (no key means no dedup). |
| `window` | how long a completed call's record lives (default `1h`, capped by `max_dedup_window`); must be at least `timeout` (`DEDUP_WINDOW_LT_TIMEOUT`). A duplicate within the window joins the original call and gets its stored result; the Handler does not run twice. |
| `scope` | CEL string naming the key's namespace. Environment: identity only (`client`, `user`, `tenant`, `op`), **never `request`** (`SCOPE_IDENTITY_ONLY`), so attach and cancel can recompute it. Default: each end user has their own scope (`user.issuer` + `user.subject`), else the tenant, else the client. An empty result means anonymous: a call claiming a key is `REJECTED/INVALID_ARGUMENT`. Use `"tenant"` to let a whole tenant share keys. |
| `max_cached_result_bytes` | largest result kept for duplicates (default 256 KiB, capped). |

Keys are 1 to 256 printable bytes. A dedup record is kept only for outcomes that make repeating pointless (`OK`, non-retryable `APP_ERROR`); it is released for outcomes where a repeat may succeed (`NO_RESPONDERS`, `OVERLOADED`, `RESPONDER_LOST`, `RESPONDER_FAILED`, `INTERNAL`, retryable `APP_ERROR`, `UNAVAILABLE`); after `DEADLINE_EXCEEDED` or `CANCELLED` the record stays running until the attempt stops and is then released too, unless a late `OK` or non-retryable `APP_ERROR` lands and is cached. So a repeat with the same key runs again. The same request sent over gRPC or HTTP hashes alike and attaches to the same call; the same key with a different request is `IDEMPOTENCY_CONFLICT`.

**`Retry`**:

| Field | Default | Meaning |
|---|---|---|
| `max_attempts` | 1 | total attempts including the first (1 = no retries); capped by `max_retry_attempts`; Callers may use fewer |
| `backoff.initial` / `multiplier` / `max` | `200ms` / `2.0` / `10s` | `initial > 0`, `multiplier >= 1.0`, `max >= initial` (`RETRY_VALUES`) |
| `backoff.jitter` | `FULL` | `NONE`, `FULL` (uniform in [0, computed]), `EQUAL` |
| `retry_on` | `[]` | which attempt outcomes are retried; everything else is final |
| `prefer_different_responder` | `true` | try another Responder on retry |

`retry_on` values: `NO_RESPONDERS`, `THROTTLED`, `OVERLOADED`, `APP_ERROR_RETRYABLE` (a declared error the Handler marked retryable, vouching nothing was committed), `UNAVAILABLE`, `RESPONDER_LOST`, `RESPONDER_FAILED`, `ATTEMPT_TIMEOUT`. `RESPONDER_LOST`, `RESPONDER_FAILED` and `ATTEMPT_TIMEOUT` are allowed **only on AT_LEAST_ONCE** ops. On an AT_MOST_ONCE op `retry_on` must be within `{NO_RESPONDERS, THROTTLED, OVERLOADED, APP_ERROR_RETRYABLE, UNAVAILABLE}` (`RETRY_SAFETY`): an AT_MOST_ONCE call is never retried after a Responder may have started it. Retries never appear in Caller code.

**`Authz`**: `call`, `serve`, `cancel`, each a CEL boolean (see below). `cancel` default (when absent): the same creating client or same non-empty scope; control-plane operators bypass.

**`GroupSelection`**, **`Collect`**, **`StreamOptions`**: as in the table above. **`Quota`**: `name` (unique in the op), `kind` (`RATE` or `CONCURRENCY`), `key` (CEL string, e.g. `"tenant"`; an empty result means the quota does not apply to that call), `rate_per_second` and `burst` (RATE: both positive, burst at least 1), `max_in_flight` (CONCURRENCY: at least 1), `mode` (`EXACT` or `LOCAL`) (`QUOTA_DEFINITION`). A quota keyed on `client`, `user` or `tenant` on an op exposed on a listener without client auth warns (`QUOTA_KEY_ANONYMOUS`).

## CEL: where it runs and what it sees

Every expression is compiled and type-checked at check/push time, including field references against the request type. Standard CEL plus the string functions `split`, `lowerAscii`, `upperAscii`, `replace`, `trim`, `join` and `matches` (RE2).

| Where | Variables |
|---|---|
| `authz.call`, `group_selection.target`, quota `key` | `client`, `user`, `tenant`, `request`, `op`, `now` |
| `idempotency.scope` | `client`, `user`, `tenant`, `op` (no `request`) |
| `authz.serve` | `client`, `op`, `group`, `now` |
| `authz.cancel` | `call`, `caller`, `op`, `now` |

`client` is `{id, labels}`; `user` is a map of the attributes the operator's issuer mapping produces (empty when no user token); `tenant` is a string; `request` is the typed request message (fields by proto name); `op` is `{id, package, service, method}`. The attribute names (`user.scopes`, `user.tenant`, `user.subject`, ...) are defined by the cluster's issuer mapping: **ask the operator which attributes exist** before writing a rule that reads them. A runtime error in an authz rule is a deny (`PERMISSION_DENIED`); in a scope, target or quota-key expression it is `INVALID_ARGUMENT`.

## Declared errors end to end

1. Declare each error as a message in the package and list its name in the op's `errors`.
2. Generation produces a typed error union per op (Rust enum, Java sealed interface of records, TS discriminated union, Python exception subclasses of `Declared`).
3. A Handler returns a declared error: the call ends `APP_ERROR`, and the Caller receives it typed. A Handler may mark it retryable (`retryable()` / `retryable=true`), vouching nothing was committed, which makes `APP_ERROR_RETRYABLE` retry apply; and may attach a human `message`.
4. Any other failure in a Handler (an unhandled exception, a panic, an undeclared error type) ends the attempt `RESPONDER_FAILED`: the stack trace is logged on the Responder only and the Caller sees a sanitized detail, never internals.
5. Over HTTP a declared error is `422` problem+json with the error message as JSON in `appError`.

## Outcomes and `executed`

Every ended call has an outcome code and an `executed` value, which tells whether repeating is safe:

| `executed` | Meaning | Typical codes |
|---|---|---|
| `YES` | a Handler ran to its result | `OK`, non-retryable `APP_ERROR` |
| `NO` | nothing ran | `REJECTED`, `THROTTLED`, `OVERLOADED`, `NO_RESPONDERS`, retryable `APP_ERROR` (vouched), `UNAVAILABLE` |
| `UNKNOWN` | a Handler may have run | `RESPONDER_LOST`, `RESPONDER_FAILED`, `STREAM_INTERRUPTED`, `DEADLINE_EXCEEDED` mid-attempt, `CANCELLED` mid-attempt |

Design consequence for authors: any op that may end `UNKNOWN` and that a Caller may repeat needs an idempotency key, so a repeat while the record lives (running, or a retained `OK` / non-retryable `APP_ERROR` result) attaches to or replays the original. After any outcome with unknown execution the key no longer protects a repeat: it is deleted after `RESPONDER_LOST`, `RESPONDER_FAILED` or `INTERNAL`, and released after `DEADLINE_EXCEEDED` or `CANCELLED` once the attempt stops (unless a late result lands), so a repeat can run the Handler a second time; `executed` (`YES` / `NO` / `UNKNOWN`) is the honest signal, and a Handler that must not run twice has to be idempotent itself. Other codes worth knowing: `DEADLINE_EXCEEDED`, `CANCELLED`, `INCOMPLETE` (a Broadcast that could not meet its Collect Policy), `IDEMPOTENCY_CONFLICT`, `RESULT_EXPIRED`, `INTERNAL`. For the full catalogue fetch `docs/spec/12-outcomes.md`.

## Combinations the registry refuses

A quick list (full rule codes in `references/registry.md`): AT_LEAST_ONCE without an idempotency source or on a streaming op; idempotency on a streaming op; BROADCAST on a streaming op; `retry_on` unsafe for AT_MOST_ONCE; `attempt_timeout` above `timeout`; `wait_for_responder` at or above `timeout`; `progress_interval` under 5 s or at or above `timeout`; `idempotency.window` under `timeout`; a request-referencing `idempotency.scope`; `key_field` that is not a singular scalar; a streaming op with a window or items that cannot be sent, or with retries above 1; `QUORUM` without a quorum; a declared error that does not resolve; a value above a cluster cap; a label no listener serves.
