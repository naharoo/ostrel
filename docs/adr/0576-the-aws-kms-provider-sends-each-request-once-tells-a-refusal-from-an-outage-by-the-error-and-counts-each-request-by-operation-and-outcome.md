# 0576. The aws-kms provider sends each request once, tells a refusal from an outage by the error, and counts each request by operation and outcome

- Status: Accepted. Amended by [0578](0578-a-scope-makes-its-dek-and-a-dek-is-opened-under-a-lock-of-their-own-idle-deks-are-dropped-and-a-credential-error-of-kms-is-asked-again.md)
- Date: 2026-12-16

## Context

[§27.3](../spec/27-payload-encryption.md) gives `new_dek` as `GenerateDataKey` and `unwrap` as `Decrypt`, says a provider that could not be reached is asked again within the call's deadline and one that refused is not, and gives the re-validation of tenant-keyed DEKs `[SD]`. [§28.3](../spec/28-observability.md) names `ostrel_kms_requests_total` with the labels `operation`, `outcome` and `node` and no values for the first two.

## Decision

- **One attempt per request.** The provider's client has the SDK's own retries off and bounded waits (3 s to connect, 10 s per attempt). The retry within the call's deadline stays where it already is, in the use cases, on the injected clock; an SDK retry would hide attempts from both the deadline and the counter.
- **Refusal or outage by the error KMS gave.** `ThrottlingException` and `RequestLimitExceeded` are throttling, `KMSInternalException`, `DependencyTimeoutException`, `KeyUnavailableException` and any other error with a 5xx status are unavailable; no answer, a timeout and a broken response are unavailable. Every other error, an unknown code included, is a refusal: asking again must be a decision the provider knows to be safe, never a default.
- **The labels `[SD]`.** `operation` is `generate_data_key` or `decrypt`; `outcome` is `ok`, `throttled`, `unavailable` or `refused`. Every attempt is one increment, so a retried need counts each request.
- **The encryption context** is `{ostrel:cluster: cluster.name, ostrel:tenant, ostrel:op}` per scope, stored with the wrapped DEK and sent again on `Decrypt` with the wrapped DEK's own `master_key_id`; the KMS key of a scope is the tenant's in `tenant_keys`, else `key_id`.
- **The check of a tenant-keyed scope `[SD]`.** The encryption side unwraps the DEK it holds again when `dek_cache.ttl` has passed since it was created or last checked; a refusal retires the DEK and fails the need with that refusal, an outage fails the need with the outage (which the use case retries) and keeps the DEK and the old check time, so the next use checks again. The decryption side needs no mechanism of its own: a cached plain DEK expires at `dek_cache.ttl` and the next open unwraps it again.

## Consequences

The bound on a shredded tenant is `dek_cache.ttl` on both sides, asserted on a manual clock against the fake KMS. During a KMS outage a tenant-keyed scope cannot seal at all once its check is due; other scopes are unaffected. The plaintext key the SDK hands back is copied into a zeroizing type, but the SDK's own response buffer is not zeroized (recorded in `DEFERRED.md`).
