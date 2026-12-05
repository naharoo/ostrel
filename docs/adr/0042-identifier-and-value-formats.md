# 0042. Identifier and value formats

- Status: Accepted
- Date: 2026-12-03

## Context

The spec fixes the shape of Ostrel's identifiers but leaves text details open: `call_id`, `reg_id`, `node_id` and `dek_id` are `c_`/`r_`/`n_`/`d_` + UUIDv7 ([§11.7](../spec/11-call-lifecycle.md), [§18.3](../spec/18-responders.md), [§27](../spec/27-payload-encryption.md), [§33](../spec/33-defaults-and-decisions.md)) without saying which UUID text form; OpIds are `<package>.<Service>/<Method>` and case-sensitive ([§8.2](../spec/08-contracts-idl.md)) without saying what a package, service or method may contain; group names match `^[a-z0-9][a-z0-9._-]{0,62}$` ([§9.5](../spec/09-registry.md)); `Ts` is `i64` unix epoch microseconds and an **AttemptRef** is `(call_id, branch, attempt)` ([§19.3](../spec/19-backend-abstraction.md)). These values become Backend keys, dedup scopes, notification channels and log fields, so two texts for one value, or a value the Backend cannot order, would split state.

All of them live as validating newtypes in `ostrel-proto::identifiers`, shared by server crates and the SDK.

## Decision

1. **Prefixed UUIDv7 identifiers** (`CallId`, `RegId`, `NodeId`, `DekId`) accept only the prefix followed by the lowercase, hyphenated 36-character UUID form, holding a version 7 UUID of the RFC 9562 variant. Uppercase hex, unhyphenated, braced and `urn:uuid:` forms, any whitespace, the nil UUID and any other version are rejected with a typed `IdError`. Display produces the same canonical form, so equal identifiers have equal text. Identifiers order by UUID, that is by creation time first. They are generated from the node's system clock and random source; nothing orders by their embedded time, which only helps locality and debugging.
2. **Contract package**: dot-separated protobuf identifiers (`[A-Za-z_][A-Za-z0-9_]*`, ASCII), the last of which is the major version segment. The version rule is matched case-sensitively, so `V1` and `v2Beta1` are rejected. A package consisting of the version segment alone (`v1`) is accepted, since the spec requires only the suffix.
3. **OpId**: a contract package, a service and a method, each a protobuf identifier, written `<package>.<Service>/<Method>`. Parsing never normalises case; exactly one `/` is allowed (a second one makes the method invalid). Every OpId therefore names an op of a package that passes the version rule; the registry's naming check and the OpId constructor share one implementation.
4. **Group name** length is counted in bytes; non-ASCII characters are rejected. `*`, which marks the unassigned queue in notification channels, is not a group name.
5. **Branch** is a closed set: `Unicast` (text `""`) or `Group(GroupName)` (text: the group name). **AttemptNumber** is a non-zero `u32`; `AttemptRef` fields are these typed values instead of `String` and `u32`.
6. **`Ts`** is a newtype over `i64` microseconds since the Unix epoch, rejecting negative values; there is no backend time before the epoch. The full non-negative `i64` range is accepted. Display is the decimal number of microseconds.

## Consequences

- Code receiving any of these types needs no re-validation; Backend adapters can use the display text directly as a key component.
- Identifiers created by other tools in another UUID text form must be normalised before reaching Ostrel; Ostrel will not normalise them silently.
- `Ts` arithmetic (deadlines, expiries) needs explicit methods when the call lifecycle is built; none exist yet, so overflow handling is decided there.
- Session identifiers are not covered: the spec gives no format for `session_id`.

## Alternatives considered

- **Accept any UUID text form and normalise on display**: rejected; two texts would then reach logs, URLs and Backend keys for one identifier before normalisation.
- **`Ts` as a bare `i64` alias** as sketched in the trait: rejected; it admits negative times and lets microseconds be mixed up with milliseconds or sequence numbers.
- **Require at least one segment before the version in a package**: not adopted; the spec does not require it.
