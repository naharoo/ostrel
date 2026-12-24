# 9. Registry

## 9.1 Unit of registration

A **contract** is one protobuf package (`acme.orders.v1`). A push carries a `FileDescriptorSet` containing every file of that package **and its full transitive dependency closure** (e.g. `acme/common/v1/money.proto`, `ostrel/options.proto`, `google/protobuf/*.proto`). Each revision is materialized at runtime as **its own `prost_reflect::DescriptorPool`**, so two contracts may embed different versions of a shared package without conflict. There is no global type namespace.

Only files belonging to the pushed package may contain services that become ops. Services in dependency files are ignored (they belong to their own contracts).

## 9.2 Canonical form and content hash

Before hashing or storing, the descriptor set is canonicalized:
1. remove `source_code_info` from every file;
2. ensure every field has `json_name` populated (compute the default lowerCamel name when absent);
3. sort files by name; keep messages/fields in declaration order;
4. serialize with deterministic protobuf encoding.

`content_hash = "sha256:" + hex(SHA-256(canonical bytes))`. SDK codegen MUST embed the canonical descriptor set (and hash) of the contract it was generated from ([§30.8](30-sdks-codegen.md)), using the same algorithm, so hashes compare equal.

## 9.3 Revisions

- Revision numbers are per contract, starting at 1, incremented by 1 on every accepted push whose content hash differs from the latest. Pushing identical content is a no-op returning the existing revision.
- The backend also maintains a **global change sequence** (`Rev` in the backend API) incremented on every revision write, deprecation change or deletion, so nodes can fetch "everything since seq N".
- Retention: the latest `registry.retained_revisions` revisions per contract are kept (for diff/rollback/UI); older ones are deleted by the sweeper, but never before `caps.max_timeout + max(caps.max_result_retention, caps.max_dedup_window) + 1 d` has passed since they stopped being the latest. If a call nevertheless references a revision that is gone (e.g. a call that outlived its deadline without `stop_grace`), the call is told `Unreadable`: nothing of it is validated or transcoded by another revision, so a result is never told by a revision it was not produced under [SD] ([ADR 0412](../adr/0412-the-node-runs-the-revisions-sweep-beside-the-others-and-a-call-whose-revision-is-gone-is-not-validated-by-the-latest.md), [ADR 0622](../adr/0622-a-result-is-never-told-by-a-revision-it-was-not-produced-under-and-an-op-that-became-invalid-is-told-by-its-method.md)). A call whose op a changed cluster policy has made INVALID in its own revision is told by the revision's own method [SD]. The latest revision is never deleted except by contract deletion.

## 9.4 Storage and distribution

- Revisions are stored in the backend (`put_revision`, [§19.3](19-backend-abstraction.md)) with: package, revision, content_hash, canonical descriptor bytes, pushed_by (control principal), pushed_at, force flag, change summary.
- Each node holds all latest revisions (and pools) in memory. Nodes learn about changes by subscribing to the `contracts` notification channel and by polling `contracts(since: last_seq)` every `housekeeping.contracts_poll_interval`.
- A newly pushed revision takes effect on each node as soon as that node loads it (eventual consistency, typically < 1 s with notifications, ≤ poll interval otherwise). Calls already admitted keep the revision and policy they snapshotted.

## 9.5 Push and check flow

`POST /api/v1/contracts:check` and `POST /api/v1/contracts:push` ([§29.1](29-control-plane.md)) accept `{ package, descriptor_set (base64 or binary multipart), force?: bool }`. `ostrel contract check|push` builds the descriptor set from `.proto` files using a pure-Rust compiler (`protox` [SD]) with include paths (`-I`) or accepts a prebuilt `--descriptor-set file.binpb` (e.g. from `buf build -o`).

Both endpoints run the **same validation pipeline**; `check` stops before writing:

1. **Parse**: the set decodes.
2. **Ownership**: the control principal satisfies the `allow` CEL of the longest matching `registry.ownership` prefix (no matching prefix ⇒ only `admin` may push) [SD]. A principal this step refuses never reaches the link.
3. **Link**: all imports are present, a descriptor pool builds. The requested package exists in the set.
4. **Naming**: package version segment ([§8.2](08-contracts-idl.md)); group names in options match `^[a-z0-9][a-z0-9._-]{0,62}$` [SD]; quota names unique per op.
5. **Options**: every `(ostrel.op)` / `(ostrel.service_defaults)` parses; no unknown fields inside them.
6. **Effective policy** resolution ([§7.2](07-configuration.md)) with the current cluster config, then the **semantic rules** ([§9.6](09-registry.md)).
7. **CEL**: every expression compiles and type-checks in its environment ([§25.6](25-auth.md)), including request-field references against the request message type.
8. **Caps** ([§7.3](07-configuration.md)).
9. **Servability** ([§24.8](24-edge-http.md)): for every op and every label in its effective `expose`, at least one listener serving that label supports the op's exchange pattern and dispatch.
10. **Breaking-change check** ([§9.7](09-registry.md)) against the latest revision, unless this is the first revision. A failure can be overridden only by `force: true` with role `admin`; forced pushes are audited.
11. **Write** (push only): `put_revision` with optimistic concurrency (`expect_prev` = latest seq seen); on conflict, re-run from step 10 once, then fail with `409`.

Response: `{ ok, revision?, content_hash, errors: [{path, code, message}], warnings: [...] , diff_summary }`. Error paths use descriptor element names, e.g. `acme.orders.v1.Orders/Create#ostrel.op.retry.retry_on`. The CLI maps them back to file/line using the source info it compiled locally.

## 9.6 Semantic validation rules

Each rule has a stable code (used in error responses). Rule codes in this section and [§9.7](09-registry.md) are immutable identifiers: never renamed, renumbered or reused; new rules get new codes ([ADR 0025](../adr/0025-comment-policy.md)).

| Code | Rule |
|---|---|
| `ALO_REQUIRES_UNARY` | `delivery: AT_LEAST_ONCE` ⇒ exchange pattern `REQUEST_RESPONSE`. |
| `ALO_REQUIRES_IDEMPOTENCY` | `AT_LEAST_ONCE` ⇒ `idempotency.source` set. |
| `IDEMPOTENCY_REQUIRES_UNARY` | `idempotency` set ⇒ `REQUEST_RESPONSE`. |
| `IDEMPOTENCY_FIELD` | `key_field` path resolves through singular message fields to a singular scalar field of type `string`, `bytes`, or any integer type; not `repeated`, not a map. |
| `DEDUP_WINDOW_LT_TIMEOUT` | `idempotency.window ≥ timeout`. |
| `BROADCAST_REQUIRES_UNARY` | `dispatch: BROADCAST` ⇒ `REQUEST_RESPONSE`. |
| `GROUP_SELECTION_UNICAST_ONLY` | `group_selection` set (non-default) ⇒ `UNICAST`. |
| `PREFERRED_NEEDS_GROUPS` | `PREFERRED` ⇒ `preferred` non-empty. |
| `TARGET_ONLY_TARGETED` | `group_selection.target` ⇒ `mode: TARGETED`. |
| `INSTANCE_PREFERENCE_UNICAST_ONLY` | an op that sets `group_selection.prefer_instance_labels` itself is `UNICAST`; a Broadcast op that inherits them ignores them [SD] ([ADR 0677](../adr/0677-the-instance-preference-is-a-field-of-the-group-selection-with-a-wait-of-two-seconds-and-two-rules.md)). |
| `INSTANCE_PREFERENCE_WAIT` | an op with a unicast preference has `prefer_instance_wait` above zero and at most 1 m [SD] ([ADR 0677](../adr/0677-the-instance-preference-is-a-field-of-the-group-selection-with-a-wait-of-two-seconds-and-two-rules.md)). |
| `COLLECT_BROADCAST_ONLY` | non-`ALL` collect policy ⇒ `BROADCAST`. |
| `QUORUM_VALUE` | `QUORUM` ⇒ `quorum ≥ 1`. (At runtime, quorum > snapshot size ⇒ `INCOMPLETE` once all branches finish.) |
| `RETRY_SAFETY` | `AT_MOST_ONCE` ⇒ `retry_on ⊆ {NO_RESPONDERS, THROTTLED, OVERLOADED, APP_ERROR_RETRYABLE, UNAVAILABLE}`. |
| `RETRY_STREAMS` | streaming exchange patterns ⇒ `max_attempts == 1`. [SD] A streaming op ignores a `retry.max_attempts` that the cluster or its service set, which stays 1, and only its own `(ostrel.op)` may set it, which this rule then refuses above 1 ([ADR 0634](../adr/0634-a-streaming-op-ignores-the-retry-attempts-its-cluster-or-service-set.md)). |
| `RETRY_VALUES` | `max_attempts ≥ 1`; `backoff.initial > 0`; `multiplier ≥ 1.0`; `max ≥ initial`. |
| `ATTEMPT_TIMEOUT` | `attempt_timeout ≤ timeout`. |
| `WAIT_LT_TIMEOUT` | `wait_for_responder < timeout`. |
| `PROGRESS_INTERVAL` | `progress_interval ≥ 5s` [SD] and `< timeout`. (SDKs send progress immediately, coalesced to ≤ 1/s, [§18.7](18-responders.md); the 5 s floor leaves margin for coalescing and network/backend latency.) |
| `SCOPE_IDENTITY_ONLY` | `idempotency.scope` may only reference identity variables (`client`, `user`, `tenant`, `op`), never `request` — scopes must be recomputable for attach/cancel, which have no request. |
| `STREAM_OPTIONS_STREAMING_ONLY` | `stream` options on a `REQUEST_RESPONSE` op ⇒ **warning** (ignored). |
| `STREAM_ALO` | streaming ⇒ `AT_MOST_ONCE`. |
| `STREAM_WINDOW_ITEMS` | streaming ⇒ `stream.window_items ≥ 1` ([ADR 0234](../adr/0234-the-call-header-payload-is-item-1-of-up-and-counts-against-its-grant-and-a-streaming-op-needs-a-window.md)). |
| `STREAM_WINDOW_BYTES` | streaming ⇒ `stream.window_bytes ≥ stream.max_item_bytes` and ≥ 1: an item that no grant can cover is never sendable [SD] ([ADR 0635](../adr/0635-a-streaming-op-whose-window-of-bytes-is-below-its-largest-item-is-refused.md)). |
| `ERRORS_RESOLVE` | every `errors` entry resolves to a message type in the pool; no duplicates. |
| `QUOTA_DEFINITION` | RATE ⇒ `rate_per_second > 0` and at most one call per microsecond, `burst ≥ 1` and a burst that spans at most a year at the rate; CONCURRENCY ⇒ `max_in_flight ≥ 1`; no quota name twice in an op. |
| `REDELIVERIES_ALO_ONLY` | `max_redeliveries` set on an `AT_MOST_ONCE` op ⇒ warning (ignored). |
| `TOKEN_FORWARD` | none (any op may set it); warning if the op has `expose` containing a label whose listener has `accept_user_auth: false`. |
| `FORWARD_TOKEN_UNENCRYPTED` | none; warning if the op's effective `forward_token` is true while `crypto.payload_encryption` has no provider: the user token of each call is kept unencrypted in the Backend until the call ends. A push warns only of an op that was not already valid and forwarding its token in the latest revision, which is the op a node warns of at startup; a node warns of every such op at startup, in its log [SD] ([ADR 0269](../adr/0269-the-unencrypted-forward-token-warning-is-a-rule-of-its-own-and-the-anonymous-key-warning-reads-the-resolved-tenant.md)). Independent of `TOKEN_FORWARD`, which warns of a different cause. |
| `QUOTA_KEY_ANONYMOUS` | none; warning if a quota of the op has a key that names `client`, `user` or `tenant` and the op's `expose` contains a label whose listener has `require_client_auth: false`, unless the key computes to something for a caller nobody identified, whose `client` and `user` are empty and whose `tenant` is the one the cluster's `tenancy.tenant` gives such a caller (no warning where it gives none, because no such caller is admitted): the warning is about a caller that no client identified and whose user token gives no attribute the key reads, which is the caller such a listener admits (a call with no token at all is refused there): it says that the quota is left out of that caller's calls (the key computes to `""`), that every call of that caller is rejected with `QUOTA_KEY_UNRESOLVED` (the key cannot be computed), or that it depends on the call (the key also reads the request, the op or the time) [SD] ([ADR 0203](../adr/0203-a-quota-keyed-by-who-calls-warns-where-a-listener-takes-callers-nobody-identified.md), [ADR 0278](../adr/0278-the-anonymous-key-warning-describes-the-caller-a-listener-without-client-auth-admits.md)). |
| `QUOTA_NAME_CLUSTER` | none; warning if a quota of the op has the name of a cluster quota whose `ops` glob matches the op: a call of the op ends `REJECTED/POLICY_INVALID` [SD] ([ADR 0204](../adr/0204-an-op-quota-named-like-a-cluster-quota-that-covers-the-op-warns-at-a-push.md)). |
| `OP_NAMES_TOO_LONG` | the full names of the op, its request, its response and each of its declared errors total at most 2048 bytes, so that a listener's `max_message_bytes` floor can count the names a frame carries beside a payload [SD] ([ADR 0629](../adr/0629-the-names-of-an-op-are-bounded-at-contract-time-so-the-floor-of-a-listeners-message-can-count-them.md)). |
| `ENCRYPTION_WITHOUT_PROVIDER` | the op's effective `encrypt_payloads` is true ⇒ `crypto.payload_encryption` has a provider: the op is INVALID rather than stored in the clear, and a call of it ends `REJECTED/POLICY_INVALID` ([ADR 0568](../adr/0568-an-op-that-encrypts-its-payloads-is-invalid-where-the-cluster-has-no-key-provider.md)). |

## 9.7 Breaking-change rules

The checker compares the previous latest revision (old) with the candidate (new), over every type **reachable** from any op's request, response, declared errors, and from those types' fields, plus every service/rpc of the package. Rules (stable codes; model: buf's `WIRE_JSON` category, slightly stricter on types [SD]):

| Code | Breaking when |
|---|---|
| `MESSAGE_DELETED` | a reachable message no longer exists. |
| `FIELD_DELETED` | a field is removed without reserving **both** its number and its name. |
| `FIELD_NUMBER_REUSED` | a field number reserved/removed before is reused with different name or type. |
| `FIELD_TYPE_CHANGED` | scalar type, message type (full name) or enum type of a field changed. |
| `FIELD_CARDINALITY_CHANGED` | singular ↔ repeated ↔ map, or explicit-presence (`optional`) changed. |
| `FIELD_NAME_CHANGED` | `name` or `json_name` changed (JSON compatibility). |
| `FIELD_ONEOF_CHANGED` | a field moved into, out of, or between oneofs. |
| `ENUM_DELETED` | a reachable enum no longer exists. |
| `ENUM_VALUE_DELETED` | a value removed without reserving **both** its number and its name. |
| `ENUM_VALUE_CHANGED` | a value's name for a given number changed. |
| `RPC_TYPES_CHANGED` | an rpc's request or response type changed. |
| `EXCHANGE_PATTERN_CHANGED` | `stream` keywords changed. |
| `DISPATCH_CHANGED` | effective dispatch changed (UNICAST ↔ BROADCAST). [SD] |
| `RPC_DELETED` | an rpc or service is removed while it has live registrations or in-flight calls ([§9.10](09-registry.md)). Removal is otherwise allowed and recorded. |

Non-breaking (allowed): adding messages, fields, enum values, rpcs, services; changing any other option (timeouts, retries, delivery mode, idempotency, authz, expose, errors…), subject to [§9.6](09-registry.md); marking deprecated. Policy changes apply to new calls only.

## 9.8 Responder compatibility at registration

A `Register` frame ([§23.4](23-edge-grpc.md)) carries the responder's **canonical descriptor set** of its contract (as embedded by codegen) and its content hash. Ostrel caches descriptor sets by hash. A registration is accepted only if, for the latest revision `L` of that contract and the responder's set `R`:

- every op being registered exists in both `L` and `R` with identical request/response type names and exchange pattern; and
- `breaking_check(old=R, new=L)` passes **or** `breaking_check(old=L, new=R)` passes (the responder is an older compatible revision, or a newer additive one).

Otherwise the registration is rejected with `INCOMPATIBLE_CONTRACT` and the list of violations. Unknown fields are preserved end-to-end on the protobuf path, so mixed revisions interoperate.

## 9.9 Startup re-validation

At node startup (and whenever a revision is loaded), every op's effective policy is re-resolved against the current config. Ops that now violate caps or semantic rules are marked **INVALID** ([§7.3](07-configuration.md)). Ops whose `expose` labels are no longer servable are also INVALID for that label only (calls via other listeners still work).

## 9.10 Lifecycle: deprecation, removal, deletion

- **Deprecation**: via standard `deprecated` option in a new revision. Effects: gRPC `Accepted` frame carries `deprecated: true`; HTTP responses carry `Deprecation: true` [SD header name per RFC 9745]; SDKs log a WARN once per op per process; metric `ostrel_deprecated_calls_total{op}`.
- **Removing an rpc/service** in a new revision is allowed only if `members(op)` is empty and no non-terminal call exists for the op (checked via backend at push time). Otherwise `RPC_DELETED`.
- **Deleting a contract** (`DELETE /api/v1/contracts/{package}`, admin): same conditions for all its ops; deletes all revisions; recorded in the audit log and the global change sequence.

## 9.11 Unknown fields

- Protobuf payloads: unknown fields are **passed through untouched** (a caller slightly ahead of the registry still works). Validation never fails solely on unknown fields.
- JSON payloads (HTTP edge): unknown JSON keys are **rejected** (`REJECTED/INVALID_ARGUMENT`) unless the op sets `json_unknown_fields: IGNORE`.

## 9.12 Request/response validation

"Schema validation" means: (1) the payload decodes against the message descriptor of the call's snapshotted revision (protobuf binary; or JSON via the proto3 JSON mapping); (2) size limits; (3) **[SD]** the following `buf.validate` (protovalidate) standard constraints, if present on fields, are enforced natively: `required`, string `min_len`/`max_len`/`pattern`/`in`/`not_in`, integer and float `gt`/`gte`/`lt`/`lte`/`const`, `repeated.min_items`/`max_items`, `enum.defined_only`, bytes `min_len`/`max_len`. Other protovalidate rules (CEL-based custom constraints, and any other rule outside this subset) are ignored in v1 with a registration **warning**; a rule of the subset that cannot be enforced (a `pattern` that does not compile, rules of another field type) rejects the push at the options step ([ADR 0068](../adr/0068-contract-push-pipeline-revisions-and-schema-validation.md)). Requests are validated by the node at admission; results by the node receiving them in `complete` (failure → `RESPONDER_FAILED` with detail `INVALID_RESPONSE`); stream items per [§16.6](16-streaming.md).
