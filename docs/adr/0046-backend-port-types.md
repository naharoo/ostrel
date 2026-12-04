# 0046. Backend port types

- Status: Proposed; amended by [0052](0052-contracts-nodes-and-membership-in-the-backend.md), [0055](0055-admission-dispatch-and-claim-in-the-backend.md), [0066](0066-expiry-sweeping-results-and-notifications-in-the-backend.md)
- Date: 2026-12-03

## Context

`ostrel-backend` holds the `Backend` trait ([§19.3](../spec/19-backend-abstraction.md)), its types, `Capabilities` ([§19.2](../spec/19-backend-abstraction.md)), `BackendError` ([§19.5](../spec/19-backend-abstraction.md)) and the `Clock` port ([§20](../spec/20-backend-memory.md)). The trait signatures are normative, but the sketch is written in loose Rust: it abbreviates or omits most types, uses `&str` and `String` where [ADR 0042](0042-identifier-and-value-formats.md) introduced validating newtypes, and uses `async_trait` without saying why. The core will hold the Backend as `Arc<dyn Backend>` and await its futures in spawned tasks. The internal records of [ADR 0041](0041-protobuf-compilation-and-internal-records.md) already fix how user data reaches the Backend (encoded and possibly enveloped bytes).

## Decision

**Async methods.** The trait uses `#[async_trait::async_trait]`, as sketched. Native `async fn` in traits is not dyn-compatible, so `Arc<dyn Backend>` would be impossible without hand-written boxed futures on all 43 methods; `async_trait` produces exactly those, with `Send` futures. The cost is one allocation per call, negligible next to a Backend round trip.

**Reused types.** Identifiers and `Ts` come from `ostrel_proto::identifiers`. Records that exist as internal protobuf messages are used as they are: `CallRecordInit`, `StoredResult`, `WrappedDek`, `AuditEvent`; `Outcome`, `Progress`, `TraceContext`, `BranchResult` and `ExchangePattern` come from `ostrel.gateway.v1`. Payloads are `bytes::Bytes`.

**Signature changes against the sketch.**

- `delete_contract`, `revision` and `revisions` take `&ContractPackage` instead of `&str`.
- `Invocation` drops `attempt: u32`, which duplicated `attempt_ref.attempt`. Its `metadata` and `forward` are `Bytes` (an encoded `CallMetadata` and `ForwardBlob`), because the call record stores them as user data that may be enveloped.
- `CollectRule` is `enum { All, FirstOk, Quorum(NonZeroU32) }` instead of `{policy, quorum: u32}`, so a quorum without a count, or a count without a quorum, cannot be written.
- `Target::Unassigned` carries `allowed_groups: Option<Vec<GroupName>>`: [§11.5](../spec/11-call-lifecycle.md) enqueues `PREFERRED` calls into the unassigned queue with `allowed_groups`, and `claim_invocations` honours it, so `dispatch` must receive it.
- The queue group of `Channel::Queue` and `Event::Enqueued` is `QueueGroup { Group(GroupName), Unassigned }` (text `*`), since `*` is not a group name.
- `Completion::Accepted { final }` is `Accepted { is_final }`; `final` is a reserved word.

**Identifiers the spec gives no format.** `SessionId`, `ClaimId`, `ExpiryId` and `Cursor` are opaque newtypes over non-empty text, defined in `ostrel-backend`. The node chooses session and claim ids; the adapter chooses expiry ids and cursors.

**Stable names.** `ExpiryKind::name()` is the variant name (`NodeLease`, …, `StreamIdle`), matching the expiry index keys of [§21.3](../spec/21-backend-redis.md) (`exp:CallDeadline`) and serving as the `kind` metric label. `Channel::name()` is `contracts`, `membership`, `queue:{op}:{group}`, `call:{call_id}` or `node:{node_id}`; no `OpId`, group name or identifier contains `:`, so names cannot collide. Adapters prefix them as their key schema requires.

**Invariants in types.** `Expired::new` rejects a subject whose kind does not match its `ExpiryKind` ([§19.4](../spec/19-backend-abstraction.md)). `Next::ends_attempt` and `Next::advances_current_attempt` state once which continuations end the attempt (`Final`, `RetryAt`, `Redeliver`) and which advance `current_attempt` (`RetryAt`, `Redeliver`, `StopAndRetryAt`), so both adapters apply the same reading. `BackendError::is_retryable` is true for `NotExecuted` and `Ambiguous`; `proves_not_executed` only for `NotExecuted`. `NotExecuted`, `Ambiguous` and `Internal` carry the adapter's error as their source; `Conflict` and `Invalid` carry a detail.

**Call record.** `CallRecord` holds the `CallRecordInit` plus the Backend-maintained fields of [§11.7](../spec/11-call-lifecycle.md). Every call has a list of branches; a unicast call has exactly one, `Branch::Unicast`, so per-branch state (`current_attempt`, counters, pending outcome, attempts) has one shape for unicast and Broadcast. `CallState` is a domain enum without the protobuf `UNSPECIFIED` value.

**Clock.** `Clock` (`fn now(&self) -> Ts`), `SystemClock` and `ManualClock` live in `ostrel-backend`, as [§20](../spec/20-backend-memory.md) places them. `ManualClock` only moves forward: `set` to an earlier time fails with `Backwards`, `advance` past the largest `Ts` fails with `Overflow`, and an advance by a fraction of a microsecond fails with `NotWholeMicroseconds` rather than being rounded. `SystemClock` truncates the system time to whole microseconds and panics on a host clock outside the `Ts` range.

**Type contents.** Types the spec names without listing fields (`NodeInfo`, `RegFilter`, `CallFilter`, `AuditFilter`, `CallSummary`, `CancelResult`, `ContractChanges`) hold what the spec's uses require and nothing more. The work package that implements a method extends its types when it needs a field.

## Consequences

- The core and adapters share one vocabulary of typed values; adapters use identifier text directly in keys and channel names.
- Every adapter pulls in `async-trait`, `bytes` and `futures-core` (`EventStream` is a boxed `futures_core::Stream`). All three were already in the dependency graph through `prost` and `tonic`.
- `SessionId` is shared with the gRPC edge and the SDK. It lives in `ostrel-backend` until a format is decided; it then belongs in `ostrel-proto::identifiers` next to the other identifiers.
- `dedup_record` and `CallSelector::IdempotencyKey` take the raw scope and key as [§19.3](../spec/19-backend-abstraction.md) specifies, while `admit` takes their SHA-256 hashes. The work package implementing them must decide where the hashing lives, without hashing in two places.

## Alternatives considered

- **Native `async fn` in traits with a separate dyn-compatible wrapper trait**: rejected; it doubles the trait for no gain.
- **Generics instead of `dyn Backend`** (`Core<B: Backend>`): rejected; the backend kind is chosen from configuration at startup, and monomorphising the whole core per adapter buys nothing measurable.
- **Keeping the sketch's `Invocation.metadata: Vec<(String, String)>` and `forward: ForwardBlob`**: rejected; the Backend would need the plaintext, which payload encryption forbids.
