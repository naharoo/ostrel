# 0072. One home for the Backends' shared rules

- Status: Proposed
- Date: 2026-12-03

## Context

The two Backends checked the same call record with the same rules and the same messages, each in its own file: `ostrel-backend-memory/src/state/call_snapshot.rs` and `ostrel-backend-redis/src/admission.rs` each read the record's call id, op id, revision, exchange pattern, policy snapshot, dispatch, attempt timers and unsupported features. Each adapter also held its own `MAX_REASON_CHARACTERS = 256`, its own `INBOX_CAPACITY = 1024` and its own `TtlError`, and the Redis key prefix was a plain `String` in the config, so `config check` accepted an empty prefix and only the Redis adapter refused it, at startup. The audit of the tests and the code quality found the duplication (F-M4 and F-M5): a rule that one adapter changes and the other does not is a rule the two Backends disagree about.

## Decision

**The port crate owns the rules both Backends share.** `ostrel-backend::types` holds:

- `ValidatedCall`, the values a Backend reads from a call's record, and `CallRecordError`, why a record does not describe the call it is admitted as. `ValidatedCall::parse` reads the record once, at admission. The in-memory adapter's `CallSnapshot` and the Redis adapter's `Admitting` are built from what it parsed; neither adapter checks what the port has already accepted. The Redis adapter keeps its own `AdmissionError` for what only it can know: a call id admitted as another call, a deadline beyond the backend time range and an unusable dispatch grace.
- `UnsupportedFeature`, so both adapters name the feature a call needs beyond the core loop the same way.
- `CancelReason`, the reason a cancel carries, at most 256 characters, and `CancelReasonError`, why a reason is too long. The adapters parse the reason with `CancelReason` and report its error.
- `Ttl` and `TtlError`, the time-to-live both adapters hold. The Redis adapter keeps what is its own: the 2^53 µs range its scripts hold exactly, checked with `Ttl::within_range`, and the refusal of a script whose ttl ends beyond that range.
- `INBOX_CAPACITY`, the number of undelivered notifications a subscription holds before it drops the oldest.

**The shared messages are one string in one place.** These messages now live in `CallRecordError` and `CancelReasonError` alone, and both adapters report them unchanged:

- `the record of call {call_id} names call {named:?}`
- `the record of call {call_id} names op {named:?}, not {op}`
- `the record of call {call_id} names revision 0`
- `the record of call {call_id} has no known exchange pattern: {value}`
- `the record of call {call_id} has no policy snapshot`
- `the policy snapshot of call {call_id} has no known dispatch: {value}`
- `the policy snapshot of call {call_id} has a zero attempt timeout`
- `the policy snapshot of call {call_id} has a zero progress interval`
- `call {call_id} needs {feature}, which the Backend does not support yet`
- `a cancel reason has {characters} characters, more than 256`

The refusals the adapters make about themselves keep their own wording: the Redis adapter still says that the Redis backend does not support a feature yet, and the in-memory adapter still says the same of the memory backend. The conformance suite checks error variants, not messages, so a shared message never decides a conformance result.

**The prefix type lives with the other config values.** `KeyPrefix` is in `ostrel-config`, beside `OpGlob`, `GroupName`, `Cidr` and `ConfigDuration`, and `backend.redis.key_prefix` deserializes into it. `config check` therefore refuses an empty prefix with the parse error, and the Redis adapter reads the prefix from that value instead of checking it again.

## Consequences

- A rule about a call's record is written once, in the port, and both adapters apply it. A change to the record's rules cannot leave the adapters disagreeing.
- The port grows types the adapters share: `ValidatedCall` and `CallRecordError` are part of the port's surface, and `ValidatedCall`'s fields are public, so an adapter reads them without re-checking them.
- The Redis adapter's admission errors no longer mirror the record's errors one for one; its `Record` variant carries the port's error.
- The in-memory adapter's call snapshot is the port's `ValidatedCall`, so its fields and their meaning live in the port.
- An empty key prefix is refused when the config is read, not when the node starts.
- No spec text changed: [§7.4](../spec/07-configuration.md) names the key prefix as a configuration value and never says what an empty one does, and [§19.1](../spec/19-backend-abstraction.md) leaves the record's rules to the Backends.

## Alternatives considered

- **Keep the validation in the adapters and share only the types.** Rejected: the rules and their messages would still be written twice, which is what the audit found.
- **Put the prefix type in `ostrel-proto`.** Rejected: the prefix is a configuration value, and `ostrel-config` already holds the typed config values of [§7.4](../spec/07-configuration.md); `ostrel-backend-redis` depends on `ostrel-config` already.
- **One error type per adapter, with the shared rules in a helper.** Rejected: the adapters would keep two error surfaces for the same rules, and the shared messages would live in a helper rather than with the rules.
