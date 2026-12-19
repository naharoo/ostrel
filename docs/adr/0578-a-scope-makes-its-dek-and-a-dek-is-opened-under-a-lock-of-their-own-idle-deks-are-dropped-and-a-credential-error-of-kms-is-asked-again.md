# 0578. A scope makes its DEK and a DEK is opened under a lock of their own, idle DEKs are dropped, and a credential error of KMS is asked again

- Status: Accepted. Amends [0576](0576-the-aws-kms-provider-sends-each-request-once-tells-a-refusal-from-an-outage-by-the-error-and-counts-each-request-by-operation-and-outcome.md). Amended by [0746](0746-the-envelope-and-the-static-key-provider-seal-with-aes-gcm-of-rustcrypto-which-clears-its-round-keys.md)
- Date: 2026-12-17

## Context

The review of the first stage found that `DekManager` held one lock over every scope while it called the key provider and the Backend, and one lock over every DEK id while it opened a DEK: a single key that KMS answers slowly (3 s to connect, 10 s per attempt) held back the sealing and the opening of every tenant. Plain DEKs of scopes that went idle were never dropped, so a tenant whose key was disabled and that then went quiet kept its plain DEK in the node for ever, where the spec has a DEK zeroized when it is evicted. The wrap of a DEK named the key the caller configured, so an alias pointed at another key made every live DEK unopenable. An entry of a channel written before items carried what they are charged made the whole read fail. Credential and clock errors of KMS were refusals, which retire a DEK and end the call without asking again.

## Decision

- **A lock per scope for making, a lock per DEK id for opening.** The map of scopes is locked only to find or add a slot and holds no await; each scope has a slot whose lock is held while its DEK is made or checked with the provider, so the needs of one scope wait for each other (one DEK per scope, as before) and no other scope waits for them. A cache hit of a scope with nothing in flight takes only its own slot. Openings queue on a gate of the DEK id, found and removed under a short lock; a waiter of a failed opening asks again itself, so a refusal costs one request of KMS for each queued opening and a failure is never inherited or cached.
- **Idle DEKs are dropped, and so cleared.** On every sealing pass the slots that hold no DEK, a DEK past `dek_rotation.max_age` or one used up are dropped, and the DEK cache drops every key whose ttl has passed (it keeps an index by expiry, so no pass scans the cache). The slots are bounded by `dek_cache.max_entries`: when they are as many, the one with the oldest DEK is dropped, which costs its scope one DEK at its next need and never a wrong key. A slot that someone holds or waits for is never dropped, which would let the scope make a second DEK. A dropped DEK is cleared when no caller still holds it: `DekPlain` holds its bytes in a `Zeroizing`, so the clearing is the type's. A node that is idle altogether runs no pass, so what it holds is dropped at its next call, not by a timer.
- **The wrap names the key KMS names.** `master_key_id` is the key id of the `GenerateDataKey` answer (an arn), and `Decrypt` is sent it.
- **Credential and clock errors are asked again (amends 0576).** `ExpiredTokenException`, `UnrecognizedClientException`, `InvalidSignatureException` and `AccessDeniedException` are unavailable, not refusals. The first three heal when credentials refresh or the clock is corrected. KMS gives a key policy that denies for good the same `AccessDeniedException` as a credential that was churning and the SDK does not tell them apart, so the reading that never weakens a delivery is taken (the milestone's decision on where `KEY_UNAVAILABLE` arises lists "access denied" with the disabled key as a refusal; that is read here as a denial KMS gives durably, which the error does not show, and the maintainer may choose differently): the call is asked again within its deadline and ends `KEY_UNAVAILABLE` if it is still denied, where a refusal would have retired the DEK at once. A disabled key, a missing key and every other unknown code stay refusals.
- **An entry without a charged field is charged its payload.** The `stream_read` script of the Redis Backend reads such an entry as charged its payload length, as the item was when it was written.
- **What stays.** `ring` builds a key schedule inside each `LessSafeKey` the envelope and the static provider make for an operation, and clears none of it when the key is dropped; that is a row of `docs/DEFERRED.md`, not a change here.

## Consequences

- A slow or silent KMS key delays only the scopes and DEKs under it; the stall tests of the testkit show another tenant sealing and another DEK opening while one request is never answered.
- A scope that is evicted for the bound re-creates a DEK at its next need, one more request of KMS: with more active scopes than `dek_cache.max_entries` the node asks for a DEK per need, which is the signal to raise the cache.
- A tenant whose key policy denies access is retried until the call's deadline instead of retired on the first answer; its calls end `KEY_UNAVAILABLE` either way, a little later.
- The DEKs a node holds in memory are bounded in number and in age by the cache's own settings.

## Alternatives considered

- One gate per scope held across the whole `sealing_key`, with the map behind a read-write lock: a cache hit would still queue behind a hanging scope check of its own scope only, which is what is wanted, but a read-write lock held across an await has no advantage over a slot per scope and invites a writer waiting behind a slow reader.
- Telling a durable `AccessDeniedException` from a transient one by its message: the message is free text and changes without notice.
- A timer that sweeps idle DEKs: a task and a clock seam for a property the next call gives for free; the spec asks for the DEK to be cleared when evicted, and eviction is what the passes do.
