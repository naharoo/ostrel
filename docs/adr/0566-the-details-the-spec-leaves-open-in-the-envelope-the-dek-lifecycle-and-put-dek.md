# 0566. The details the spec leaves open in the envelope, the DEK lifecycle and `put_dek`

- Status: Accepted
- Date: 2026-12-16

## Context

[§27](../spec/27-payload-encryption.md), [§19](../spec/19-backend-abstraction.md) and [§21.3](../spec/21-backend-redis.md) leave a handful of details to the implementation, each of which a test pins.

## Decision

- The `seq` of the associated data is written as decimal ASCII digits, and `call_id` and `op_id` as their text; `0` for a payload that is not a stream item.
- A `dek_id` of zero bytes is refused at seal and on parse; one of 255 bytes seals and one of 256 is refused.
- A DEK is retired when its age reaches `dek_rotation.max_age` exactly (the need at that instant creates a new one) and after `dek_rotation.max_uses` encryptions (the next need creates a new one). A DEK whose wrapped record could not be stored is never used: the store is awaited before the key is handed out, and a failed store leaves the scope without a current DEK. One creation at a time per node: concurrent first needs of a scope share the DEK.
- A cached plain DEK lives `dek_cache.ttl` from the instant it was cached, however often it is read, and a full cache drops the least recently used. A dropped key is cleared when the last holder lets go.
- The wrapped DEK's `created_at` is the node's Backend time at creation and its `expires_at` is `created_at + max_age + caps.max_timeout + max(caps.max_dedup_window, caps.max_result_retention) + 1 day`; a configuration whose sum does not fit a duration is refused, as is a clock too near the end of time to date a DEK.
- `put_dek` refuses, as `Invalid`, a `dek_id` that is not a `d_` id and an `expires_at` that is not after Backend time or beyond the time range of Backend time, and stores nothing. A second `put_dek` of an id that is live changes nothing and succeeds, whatever it carries; one of an id that expired stores the new record. `dek` answers absent for an unknown id and for an expired one, on Backend time. The Redis adapter keeps the encoded record and its expiry in `dek:{dek_id}` with a native expiry at `expires_at`; the memory adapter drops expired DEKs on each put.
- The static provider's master-key document must hold exactly one `active` key, unique non-empty ids, and base64 keys of 32 bytes; the config's validation checks only that the document is configured, so the provider refuses a bad document when it reads it.

## Consequences

Each rule is a refusal or a boundary that no spec sentence contradicts and none weakens a guarantee: the stricter choice was taken wherever one existed. The decimal `seq` is the one choice a second implementation must copy to open another's envelopes.
