# 14. Idempotency & deduplication

## 14.1 When dedup applies

An op is **idempotent** iff `idempotency.source` is set. Dedup applies only to `REQUEST_RESPONSE` ops (registry-enforced) and only when a key is present for the call. `AT_LEAST_ONCE` requires idempotency.

## 14.2 Key extraction

- **`key_field`**: the key is read from the decoded request at the dotted path. `string`/`bytes` MUST be non-empty; integer fields: if declared `optional`, presence is required; otherwise any value (including 0) is accepted [SD]. Missing/empty → `REJECTED/INVALID_ARGUMENT`. Canonical string form: strings as-is (UTF-8), bytes as base64url without padding, integers in decimal. A caller-supplied out-of-band key is ignored (warning logged at DEBUG). The generated stub refuses to send a request whose key field is missing/empty (client-side check, [§30.6](30-sdks-codegen.md)).
- **`key_header`**: the key comes from the call header (`idempotency_key` in gRPC `CallHeader`; `Idempotency-Key` HTTP header). For `AT_LEAST_ONCE` ops the key is REQUIRED (`REJECTED/INVALID_ARGUMENT` if missing) — the SDKs auto-generate a random key (UUIDv4) per logical call when the application doesn't supply one, and reuse it on SDK-level resubmissions. For `AT_MOST_ONCE` ops the key is optional (no key ⇒ no dedup).
- Key constraints: 1–256 bytes after canonicalization, printable [SD]: a Unicode control character, a line or paragraph separator and a bidirectional control do not print, a space and a letter of any script do ([ADR 0112](../adr/0112-the-core-reads-writes-and-scopes-an-idempotency-key-and-answers-a-duplicate-from-what-admit-says.md)). A key field behind an absent message is missing.

## 14.3 Scope

The dedup scope is a string computed by the CEL expression `idempotency.scope`. Its environment contains **identity variables only** (`client`, `user`, `tenant`, `op`) — never `request` — so that the same scope can be recomputed for a caller that attaches or cancels without a request (registry rule `SCOPE_IDENTITY_ONLY`). Default [SD]:

```cel
has(user.subject) ? "user:" + user.issuer + "|" + user.subject
  : (tenant != "" ? "tenant:" + tenant
  : (client.id != "" ? "client:" + client.id : ""))
```

(`user.issuer` is an automatic attribute set to the validated `iss`, [§25.3](25-auth.md), so equal `sub` values from different IdPs never share a scope.)

The default puts each end user in their own scope (so users of the same tenant cannot see, attach to or cancel each other's calls), falls back to the tenant for service-to-service calls, then to the client. Examples of explicit scopes: `"tenant"` (whole tenant shares keys), `"client.id"`. An empty scope result means **anonymous**: for a call of an idempotent op that claims a key → `REJECTED/INVALID_ARGUMENT` (a call that claims none is admitted); attach and cancel by anonymous callers → `REJECTED/PERMISSION_DENIED`. The scope is stored in every call record (for non-idempotent ops computed with the default expression) and used by attach/cancel authorization ([§17](17-cancellation-detach-attach.md)).

## 14.4 Dedup record

Backend record keyed by `(op_id, sha256(scope), sha256(key))`:

| Field | Description |
|---|---|
| `call_id` | the call that owns the key |
| `request_hash` | `sha256` over the **deterministic protobuf encoding** of the validated request (fields ordered by number, map entries ordered by key, unknown fields appended in received order). JSON requests are transcoded to protobuf first, so equivalent gRPC and HTTP requests hash identically. |
| `state` | `IN_FLIGHT` or `COMPLETED` |
| `cached` | whether the final result/error is retained |
| `admitted_at`, `expires_at` | `IN_FLIGHT` records do not expire by time (a record is absent exactly at its `expires_at`); instead they are treated as **absent** when the referenced call record no longer exists (lost, e.g. in a Redis failover) — checked inside `admit` and by the sweeper. On completion `expires_at = max(admitted_at + window, completed_at)` |

## 14.5 Admission behaviour (inside `admit`)

| Existing record (not expired) | Request hash | Result |
|---|---|---|
| none | — | create `IN_FLIGHT` → new call (`Admitted`) |
| `IN_FLIGHT` | equal | `Attached{call_id}` — the caller becomes an attachment of the running call, with its own deadline ([§11.9](11-call-lifecycle.md)) |
| `IN_FLIGHT` or `COMPLETED` | different | `Conflict` → `IDEMPOTENCY_CONFLICT` (with the existing `call_id`) |
| `COMPLETED`, `cached` | equal | `Attached{call_id}` → the stored final outcome/result is returned immediately |
| `COMPLETED`, not cached | equal | `Attached{call_id}` → `RESULT_EXPIRED` (detail_code = original final code) |

The caller that attaches or conflicts is not stored as a call; the Backend keeps its answer until that caller's deadline, so that the same call id sent again (after a lost answer) gets the same answer, with `made` saying it is a replay, and one racing parallel admit gets exactly one new call. A call id sent again with another request is refused as a conflict of the call id.

The `Accepted` frame of a caller that attaches carries the `revision`, `deprecated`, `effective_timeout`, `effective_max_attempts` and `effective_wait_for_responder` of the call it joined, as stored with that call and not resolved again for this request, whatever the op's policy has become since; its `deadline` is its own and never later than the call's. A call that has ended is told the same ([ADR 0212](../adr/0212-a-caller-that-joins-a-call-is-told-the-values-of-that-call.md)) [SD]. A node that cannot read the call it attached a caller to ends that admission `INTERNAL` with `executed: UNKNOWN`, and the same key and request sent again are attached again; a revision of the call the node cannot read is not reported `deprecated` [SD].

Rate quotas are consumed by every admission including attaches; the concurrency quota is checked and a slot taken only when a new call is created — i.e. `admit` evaluates rate quotas, then the dedup lookup, then (only for a new call) concurrency quotas, then creates the dedup record — so a resubmission or duplicate of a running call is never `THROTTLED` by concurrency [SD; consistent with L107: quotas are still checked before the dedup **claim**]. Attached callers' traces get a span link to the original call's trace ([§28.1](28-observability.md)).

## 14.6 Record lifecycle by final outcome

| Final outcome | Dedup record |
|---|---|
| `OK`, non-retryable `APP_ERROR` | → `COMPLETED`; result cached if its encoded size ≤ `max_cached_result_bytes`, else `cached=false` |
| `INCOMPLETE` (broadcast) | → `COMPLETED`; the full set of branch results cached if total size ≤ limit |
| retryable `APP_ERROR`, `NO_RESPONDERS`, `OVERLOADED`, `RESPONDER_LOST`, `RESPONDER_FAILED`, `UNAVAILABLE`, `INTERNAL` | **released** (deleted) so a later request with the same key executes |
| `DEADLINE_EXCEEDED`, `CANCELLED` | stays `IN_FLIGHT` until the execution stops (responder result, cancel ack, or lease loss). A late `OK`/non-retryable `APP_ERROR` → `COMPLETED` and cached; otherwise released. |
| `REJECTED`, `THROTTLED` | no record was created |
| `IDEMPOTENCY_CONFLICT`, `RESULT_EXPIRED` | existing record unchanged |

While a call is retrying (`BACKOFF`), its record stays `IN_FLIGHT`; release happens only on the final outcome. A call whose final outcome is decided while its attempt is still stopping is not final until the attempt ends, so a duplicate of a stopping call attaches and starts no second execution.

The size a result counts against `max_cached_result_bytes` is the length of an `OK`'s response and of a declared error's encoded error; a result over the limit is not cached, and the record of such a call still completes. Only the record is affected: the call keeps its stored result for its result retention ([§14.7](14-idempotency-dedup.md)) and its own caller reads it by call id, while a duplicate that finds `cached` false is answered `RESULT_EXPIRED` by the core ([ADR 0104](../adr/0104-how-the-backend-applies-retries-redelivery-and-stopping-attempts.md)).

## 14.7 Retention

The stored result of an idempotent call is kept until `max(completed_at + result_retention, dedup expires_at)`; for non-idempotent calls, and for an idempotent call whose record was released, until `completed_at + result_retention`. Payloads are encrypted if `encrypt_payloads` ([§27](27-payload-encryption.md)).

## 14.8 Window validation

Registry rejects `window < timeout` (`DEDUP_WINDOW_LT_TIMEOUT`).

## 14.9 Caveat

Dedup prevents duplicate **calls** from reaching handlers; it cannot prevent duplicate **executions** caused by `AT_LEAST_ONCE` redelivery or retries of `RESPONDER_LOST`/`RESPONDER_FAILED`/`ATTEMPT_TIMEOUT`. Handlers receive `idempotency_key` and `attempt` to dedup their own side effects.
