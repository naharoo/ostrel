# 0267. A forwarded token is a field of the call record of its own, and the Backend deletes it when the call becomes terminal

- Status: Accepted. Amended by [0273](0273-the-memory-adapter-keeps-a-forwarded-token-in-one-place-and-no-port-operation-returns-it-once-the-call-is-terminal.md): the memory adapter keeps the token in one place and the property pinned is that no port operation returns it once the call is terminal
- Date: 2026-12-13

## Context

[§25.8](../spec/25-auth.md) says that when an op sets `forward_token: true` the raw on-behalf-of JWT reaches the Responder in `Invocation.forwarded_token`, and that it "is stored in the call record … and deleted when the call becomes terminal". The M4 plan repeats it: the token is deleted when the call ends, whatever the ending.

The call record holds `forward`, an encoded `ForwardBlob` that is user data and may be enveloped by payload encryption ([§27](../spec/27-payload-encryption.md)), so no adapter can read inside it. `ForwardBlob.token` was the natural home, and it cannot be deleted: on Redis `init` and `forward` are values of fields of a hash that a Lua script cannot rewrite, and no Backend method hands the core a hook that runs when a call becomes terminal. Every ending of a call runs inside the Backend, in `complete`, `cancel` or `resolve`, and a call ends there, on the Backend's clock, for reasons the core does not see (a deadline, a lost lease, a queue expiry).

This changes the Backend port and the Redis key schema, as M3 did for the streams ([ADR 0241](0241-the-backend-names-the-streaming-calls-of-a-node-and-a-call-leaves-every-node-in-the-step-that-ends-it.md), [ADR 0252](0252-a-stream-that-breaks-its-policy-is-ended-by-a-resolve-that-carries-the-outcome-and-its-items-are-judged-where-they-are-taken.md)).

## Decision

1. **The token is part of what `admit` is given, beside the record.** `NewCall.forwarded_token: Option<ForwardedToken>`. `ForwardedToken` wraps the token's bytes, never empty, and its `Debug` output is `ForwardedToken(<redacted>)`; it has no `Display`. An empty token is `Invalid` on every adapter, and nothing is written.
2. **The Backend stores it as a field of the call record of its own** and never inside `init` or `forward`. On Redis it is the `forwarded_token` field of the `call:{call_id}` hash, the last argument of `admit`. In memory it is a field of the stored call, of a Broadcast's head, of each branch and of its call-level record.
3. **The Backend hands it back, and drops it in the step that makes the call terminal.** `Invocation.forwarded_token` carries it to every claim, so a redelivered or retried attempt carries it too; `CallRecord.forwarded_token` reads it back. On Redis `finish_call`, which every ending of a call or of a Broadcast goes through, deletes the field (`HDEL`) in the same script that writes `COMPLETED`. In memory the one step that completes a call, and the one that completes a Broadcast, drop it. No adapter evaluates anything or decides a retry for it.
4. **Two sends of `admit` are the same call whatever their token** (`NewCall::is_the_same_call_as` leaves it out), so a send of a call that already ended is a replay, never a conflict, and never brings the token back.
5. **The core stores it for an op whose effective `forward_token` is true and for no other**, from the token the caller presented, and only for a call that has a user. `ForwardBlob.token` is retired (field 3 and the name `token` are reserved), so no node can write the token into a blob that outlives the call. A node reading a blob an older node wrote skips the retired field.
6. **The edge delivers it** from `Invocation.forwarded_token` into the `forwarded_token` of the Responder's `Invocation` frame; a token that is not text is refused as `UnreadableInvocation::ForwardedToken` with an error that does not hold it.
7. **Redaction.** The token is in no log line, `Debug` output, error, span field, metric label or key. A script reply whose token field is not text is reported as `<redacted>`.

The conformance codes F347 to F354 pin the behaviour on every adapter: the token reaches the claim and the record; a call holds it while it waits, backs off or is redelivered; it is gone, read back through the port after the call is demonstrably `COMPLETED`, after each result, each cancel, each resolution that ends a call (the deadline, a queue expiry, a failure of an unclaimed attempt, the end of a wait, a lost lease, a stop grace, an attempt timeout, a missed progress report), each stream resolution and each ending of a Broadcast; and it stays gone when an ending or an admission is sent again.

## Consequences

- The deletion is as atomic as the ending: there is no window in which a terminal call holds a token, and no ending the core can forget.
- While a call lives, the token sits unencrypted in the Backend, in a hash field of its own: visible to anyone who can read the Redis keyspace, to replicas and to an append-only file, and a script argument is visible in the slow log and `MONITOR` as a request payload already is. The node says so at startup (decision 6 of M4, not this ADR); Milestone M7 encrypts this one field with the payload envelope, which this shape allows because the token is one value with one reader.
- `CallRecord.forwarded_token` makes the token readable through `Backend::call`. The core and the control plane never copy it into anything they show, log or return; the type's `Debug` keeps an accidental print safe.
- A token that outlives its call comes from a copy the ending does not clear, or from an ending that does not go through the step the adapters clear in. The conformance codes enumerate the ending reasons of the port, so a new reason or a new terminal path needs a code of its own; [0273](0273-the-memory-adapter-keeps-a-forwarded-token-in-one-place-and-no-port-operation-returns-it-once-the-call-is-terminal.md) adds the other half, that no port operation returns the token once the call is terminal, which F347 to F354 did not pin.
- The Backend never learns the token's content, expiry or issuer: it is bytes with a lifetime.

## Alternatives considered

- **A separate key with its own TTL**: rejected. [§25.8](../spec/25-auth.md) says the token is stored in the call record and deleted when the call becomes terminal; a TTL deletes it at some time, not at the ending, and a call can outlive any TTL the Backend could pick.
- **The token inside `ForwardBlob`, rewritten by the core after the ending**: rejected. The core does not see every ending, and Lua cannot rewrite a field of the blob, so it would outlive a call that ended by the deadline or a lost lease.
- **A method `drop_forwarded_token` the core calls at each ending**: rejected. It is a second write that a crash or a missed ending leaves undone, which is the failure the ADR exists to prevent.
- **Keeping `ForwardBlob.token` unused**: rejected. A stray writer would put a token where nothing deletes it; reserving the field makes that impossible.
