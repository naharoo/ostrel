# 12. Outcomes

## 12.1 Outcome structure

```proto
message Outcome {
  OutcomeCode code = 1;
  Executed executed = 2;          // EXECUTED_UNSPECIFIED, NO, YES, UNKNOWN
  RejectReason reject_reason = 3; // only for REJECTED
  AppError app_error = 4;         // only for APP_ERROR
  string detail = 5;              // sanitized human-readable detail (§12.6)
  string detail_code = 6;         // machine code, e.g. "INVALID_RESPONSE", "PROGRESS_TIMEOUT", "DRAIN_TIMEOUT", "USER_AUTH_NOT_ACCEPTED", "PATTERN_UNSUPPORTED", "CONTENT_TYPE_UNSUPPORTED", "ACCEPT_UNSUPPORTED", "METHOD_NOT_ALLOWED", "FIELD_TOO_LARGE"
  uint32 attempts = 7;            // attempts made
  google.protobuf.Duration retry_after = 8;   // hint for THROTTLED / OVERLOADED / NO_RESPONDERS
  string call_id = 9;             // empty for REJECTED/THROTTLED (no call created)
  QuotaLimit quota_limit = 10;    // [SD] THROTTLED by a quota: which one and what it allows (ADR 0643)
}
message QuotaLimit { string quota = 1; uint32 limit = 2; google.protobuf.Duration window = 3; }  // [SD] a rate quota's burst and the time it takes to refill; a concurrency quota's maximum, no window
message AppError {
  string type = 1;                // fully-qualified declared error message name
  bytes payload = 2;              // encoded declared error message
  bool retryable = 3;
  string message = 4;             // optional human message from the handler
}
```

## 12.2 Outcome catalogue

Legend — *Level*: A = attempt-level (produced by a responder attempt), C = call-level only. *Executed*: of the attempt/call. *Dedup*: effect on the dedup record when this is the call's **final** outcome ([§14.6](14-idempotency-dedup.md)). *Retry*: whether it may trigger a retry when listed in `retry_on` ([§13](13-retries-redelivery.md)).

| Code | Level | Meaning | Executed | Dedup (final) | Retry-eligible |
|---|---|---|---|---|---|
| `OK` | A | Handler returned success. | YES | cache result | — |
| `APP_ERROR` (non-retryable) | A | Handler returned a declared error. Deterministic. | YES | cache error | never |
| `APP_ERROR` (retryable) | A | Handler returned a declared error with `retryable=true`, vouching nothing was committed. | NO (vouched) | release | `APP_ERROR_RETRYABLE` (AMO & ALO) |
| `REJECTED` | C | Refused before dispatch (see reasons). | NO | no record | never |
| `THROTTLED` | C | A caller quota rejected admission ([§26](26-quotas-capacity.md)). | NO | no record | `THROTTLED` (AMO & ALO) |
| `OVERLOADED` | C/A | Registrations exist but none claimed the invocation before its queue expiry (capacity or group concurrency). | NO | release | `OVERLOADED` (AMO & ALO) |
| `NO_RESPONDERS` | C/A | No live registration within `wait_for_responder` (or zero groups for broadcast). | NO | release | `NO_RESPONDERS` (AMO & ALO) |
| `UNAVAILABLE` | C | Backend unreachable and the adapter **proves** the admission was never executed ([§11.1](11-call-lifecycle.md)). Nothing delivered, no record. Also a node that refuses an admission before it asks the Backend anything, because its recent admissions went unconfirmed (`detail_code: BACKEND_NOT_CONFIRMING` [SD], [§11.1](11-call-lifecycle.md)), or because its node's admission queue is full or the call's deadline passed in it (`ADMISSION_QUEUE_FULL`, `ADMISSION_DEADLINE_PASSED` [SD], [§11.1](11-call-lifecycle.md)), or because the contract of its op is being deleted and a shard refused the call (`CONTRACT_BEING_DELETED` [SD], [ADR 1516](../adr/1516-a-contract-deletion-closes-its-ops-to-admission-on-every-shard-before-it-looks-for-their-calls.md)). | NO | no record | `UNAVAILABLE` (AMO & ALO; [ADR 0033](../adr/0033-unavailable-retry-safe-for-at-most-once.md)) |
| `RESPONDER_LOST` | A | Attempt lease expired (responder silent: process died, network partition). | UNKNOWN | release | `RESPONDER_LOST` (ALO only); ALO redelivery first ([§13.6](13-retries-redelivery.md)) |
| `RESPONDER_FAILED` | A | Handler threw/crashed in a live process; reply failed schema validation (`INVALID_RESPONSE`); undeclared error type; missed `progress_interval` (`PROGRESS_TIMEOUT`); responder drain timeout (`DRAIN_TIMEOUT`). | UNKNOWN | release | `RESPONDER_FAILED` (ALO only) |
| `DEADLINE_EXCEEDED` | C/A | Call deadline passed (call-level, [§11.9](11-call-lifecycle.md)), `attempt_timeout` passed (attempt-level, `detail_code: ATTEMPT_TIMEOUT`, [§13.4](13-retries-redelivery.md)), or stream idle timeout (`IDLE_TIMEOUT`). Running attempts stop per [§11.10](11-call-lifecycle.md). | NO / UNKNOWN | release (after the stop completes, [§11.10](11-call-lifecycle.md)) | attempt-level only: `ATTEMPT_TIMEOUT` [SD] (ALO only) |
| `CANCELLED` | C | Explicit cancel ([§17](17-cancellation-detach-attach.md)), or a broadcast branch stopped because the collect policy was satisfied (`COLLECT_SATISFIED`). `executed` per [§12.5](12-outcomes.md). | NO / UNKNOWN | release (after the stop completes, [§11.10](11-call-lifecycle.md)) | never |
| `STREAM_INTERRUPTED` | C | A node under either side of a stream died, drained, or a Session carrying the stream dropped. | UNKNOWN | n/a | never |
| `INCOMPLETE` | C | Broadcast collect policy not satisfied; branch outcomes included. | per branches | cache full set | never (branches retry individually) |
| `IDEMPOTENCY_CONFLICT` | C | Same idempotency key (in scope) with a different request hash. [SD] Also an attach that expected another op than the call's (`detail_code: ATTACH_OP_MISMATCH`, [§17.4](17-cancellation-detach-attach.md)). | NO | unchanged | never |
| `RESULT_EXPIRED` | C | Duplicate/attach found the call completed but its result is not retained (too large to cache, or retention elapsed). Contains original final code in `detail_code`. | YES/UNKNOWN (of original) | unchanged | never |
| `INTERNAL` [SD] | C | Unexpected Ostrel error, or an ambiguous backend failure during admission (`BACKEND_AMBIGUOUS`, call_id returned for attach, [§11.1](11-call-lifecycle.md)), or undecryptable payload (`KEY_UNAVAILABLE`). | UNKNOWN | release (or unchanged if the record's state is unknown) | never |

`RetryOn` includes `ATTEMPT_TIMEOUT = 8` (ALO only; [ADR 0036](../adr/0036-attempt-timeout-retry.md)).

## 12.3 REJECTED reasons

`UNAUTHENTICATED`, `PERMISSION_DENIED`, `INVALID_ARGUMENT`, `NOT_FOUND` (unknown op, an op whose contract was deleted, not exposed on this listener, unknown call_id), `PAYLOAD_TOO_LARGE`, `UNSUPPORTED` (exchange pattern/dispatch/content type not supported on this listener; `detail_code: PATTERN_UNSUPPORTED` for an exchange pattern or dispatch, `CONTENT_TYPE_UNSUPPORTED` for a content type, `ACCEPT_UNSUPPORTED` for an `Accept`, `METHOD_NOT_ALLOWED` for a method a route does not take [SD]), `POLICY_INVALID` (op marked INVALID, [§7.3](07-configuration.md); a policy value or expression the node cannot apply; a quota that cannot be enforced, [§26](26-quotas-capacity.md)), `INCOMPATIBLE_CONTRACT` (registration only), `SDK_UNSUPPORTED` (SDK below support window, [§30.9](30-sdks-codegen.md)).

## 12.4 Application errors

- Declared in the op's `errors` list. Handlers return them via the generated typed error union; the SDK sends `AppError{type, payload, retryable, message}`.
- The receiving node validates: `type` is declared for the op (else → `RESPONDER_FAILED/UNDECLARED_ERROR`), payload decodes as that type (else → `RESPONDER_FAILED/INVALID_RESPONSE`), and **[SD]** the payload fits `caps.max_response_bytes` as a result's does (else → `RESPONDER_FAILED/INVALID_RESPONSE`).
- Any other exception/error escaping the handler → SDK reports `RESPONDER_FAILED` with sanitized detail.

## 12.5 Call-level executed

Per attempt: `OK`/non-retryable `APP_ERROR` → YES; retryable `APP_ERROR` → NO; claimed then lost/failed/timed-out/cancel-acked → UNKNOWN; never claimed → NO. The call's `executed` is the final attempt's value if YES; otherwise UNKNOWN if any attempt was UNKNOWN or YES; otherwise NO. For broadcast: per branch the same; call-level `executed` = YES if any branch YES, else UNKNOWN if any UNKNOWN, else NO.

A node that keeps this section never sends `EXECUTED_UNSPECIFIED` in a `Final`, so a caller reads it only from a node that does not, or from one whose `Executed` has grown a value this SDK's version does not know. **An SDK reports both as `EXECUTED_UNSPECIFIED` and neither as UNKNOWN**: UNSPECIFIED is the absence of an answer, while UNKNOWN is the node answering that the handler may have run, and it is that answer, not the absence, which says a call of an at-most-once op must not be repeated. An SDK that folds the two together makes a claim on the node's behalf that the node did not make, and silently turns a call the caller could have repeated into one it believes it cannot [SD].

## 12.6 Error detail sanitization

- `detail` strings from responders are truncated to 1 KiB [SD], control characters removed. Stack traces are never forwarded to callers; SDKs log them locally on the responder side.
- `detail` generated by Ostrel never contains: token contents, secret values, internal hostnames/IPs, backend error messages (these are logged with the call_id instead, and the caller gets a generic detail plus `call_id`).
- `REJECTED/PERMISSION_DENIED` details never reveal which CEL clause failed (logged at DEBUG on the node with call context).
