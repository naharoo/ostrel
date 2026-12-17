# 27. Payload handling & encryption at rest

## 27.1 What is stored

Request payloads, results, cached dedup results/errors, stream items, app error payloads, custom metadata, forwarded identity blobs and forwarded raw tokens. Ostrel-readable metadata (op, states, timestamps, `expires_at`, hashes, ids) is always plaintext. Of an application error only the `payload` is user data (enveloped with purpose `app_error`); its `type`, `retryable` and `message` are Ostrel-readable, so the backend returns them in `Outcome.app_error`.

## 27.2 Encryption (optional)

- Enabled by `crypto.payload_encryption.provider` ≠ `none` **and** the op's effective `encrypt_payloads: true` (cluster default may set it true for all ops). When a provider is configured, forwarded raw tokens are always encrypted regardless of `encrypt_payloads` [SD].
- An op whose effective `encrypt_payloads` is true on a cluster whose provider is `none` is INVALID (rule `ENCRYPTION_WITHOUT_PROVIDER`, [§9.6](09-registry.md)): its calls end `REJECTED/POLICY_INVALID`, and its payloads are never stored in the clear.
- Algorithm: AES-256-GCM, 96-bit random nonces, applied by the core before data reaches the backend (so it is identical for every backend).
- Envelope format (binary):
  `0x01 (version) | provider (u8: 1 static, 2 aws-kms) | dek_id_len (u8) | dek_id (utf-8) | nonce (12 B) | ciphertext || tag (16 B)`
- Associated data: `"ostrel-v1" 0x00 call_id 0x00 op_id 0x00 purpose 0x00 seq` where `purpose ∈ {request, result, app_error, item_up, item_down, metadata, forward, token, user_attributes}` and `seq` is the stream item seq or `0`. Ciphertexts therefore cannot be moved between calls, purposes or positions.
- A call whose DEK cannot be created is refused `INTERNAL` (detail_code `KEY_UNAVAILABLE`, `executed: NO`) with nothing written; a provider that could not be reached is asked again within the call's deadline, one that refused is not. A payload read back that is no envelope for its call, op and purpose ends the call `INTERNAL` with detail_code `PAYLOAD_CORRUPT` [SD] ([ADR 0569](../adr/0569-a-claimed-invocation-says-whether-its-call-encrypts-and-a-payload-that-cannot-be-opened-ends-its-call.md)). A result whose key the provider refuses ends its call `INTERNAL` (detail_code `KEY_UNAVAILABLE`); one whose key it could not reach is recorded when the Responder delivers it again; and a stored result that cannot be opened is told to the party as `INTERNAL` with `PAYLOAD_CORRUPT` or `KEY_UNAVAILABLE` and no payload, a cached dedup answer being opened with the associated data of the call that produced it [SD] ([ADR 0570](../adr/0570-the-result-a-call-keeps-is-sealed-where-it-is-written-and-opened-where-a-party-is-answered-with-it.md)). A result whose key the provider could not reach is asked for again until the call's deadline before it is told so, and a result whose key the provider refuses ends the attempt that reported it with `executed: YES` [SD] ([ADR 0579](../adr/0579-a-result-whose-key-is-refused-ends-its-reporting-attempt-a-stale-attempt-is-never-delivered-a-resent-sealed-item-keeps-its-envelope-and-a-stored-result-asks-for-its-key-again.md)).
- Default: **off**. At startup, if the backend connection is not TLS, a WARN is logged (regardless of encryption).

## 27.3 Key providers

Trait (in `ostrel-crypto`):

```rust
#[async_trait]
pub trait KeyProvider: Send + Sync {
    fn id(&self) -> u8;
    async fn new_dek(&self, scope: &DekScope) -> Result<(DekPlain, WrappedDek)>;   // generate + wrap
    async fn unwrap(&self, w: &WrappedDek) -> Result<DekPlain>;
}
```

DEK lifecycle (common to all providers):
1. A node creates a DEK per **DEK scope** on first need; wrapped DEK is stored in the backend (`put_dek`) under `dek_id` (`d_` + UUIDv7) **before** first use.
2. The plaintext DEK is cached in memory (zeroized on eviction).
3. Rotation: a node retires its current DEK for a scope after `dek_rotation.max_age` (default 1 h) or `dek_rotation.max_uses` encryptions (default 2^24 [SD], well below the AES-GCM random-nonce bound), whichever first.
4. Decryption: look up `dek_id` → in-memory cache, else `dek()` from the backend → `unwrap` → cache (LRU, `dek_cache.max_entries` default 10 000, `dek_cache.ttl` default 5 min [SD]).
5. Wrapped DEK retention: `expires_at = created_at + max_age + caps.max_timeout + max(caps.max_dedup_window, caps.max_result_retention) + 1 d` [SD] — longer than any payload that could reference it.

**`static` provider**: master keys from `crypto.payload_encryption.static.keys_env|keys_file`:
```json
{"keys":[{"id":"pk-2026-12","status":"active","key":"<base64 32 bytes>"},
         {"id":"pk-2026-06","status":"decrypt_only","key":"…"}]}
```
DEKs are random 32-byte keys wrapped with the active master key using AES-256-GCM (AAD = `dek_id`). `decrypt_only` master keys unwrap old DEKs. Rotation: add new active, keep old as decrypt_only until all wrapped DEKs referencing it expired.

**`aws-kms` provider**:
```yaml
crypto:
  payload_encryption:
    provider: aws-kms
    aws_kms:
      key_id: arn:aws:kms:eu-west-1:123456789012:key/…      # or alias/…
      region: eu-west-1
      dek_scope: tenant_op          # cluster | tenant | tenant_op   [SD default tenant_op]
      tenant_keys:                  # optional per-tenant master keys (crypto-shredding)
        acme: arn:aws:kms:…:key/…
    dek_rotation: { max_age: 1h, max_uses: 16777216 }   # provider-independent (§7.4)
    dek_cache: { max_entries: 10000, ttl: 5m }
```
- `new_dek` → `GenerateDataKey(KeyId, KeySpec=AES_256, EncryptionContext)`; `unwrap` → `Decrypt(CiphertextBlob, EncryptionContext, KeyId)`. The encryption context is stored with the wrapped DEK: `{ "ostrel:cluster": <cluster>, "ostrel:tenant": <tenant or "-">, "ostrel:op": <op or "*"> }` per `dek_scope`. With `tenant_op` (default), CloudTrail shows key usage per tenant and op; KMS calls ≈ one `GenerateDataKey` per node per (tenant, op) per rotation period plus one `Decrypt` per node per DEK seen — never per message.
- Credentials: AWS default chain (EKS Pod Identity or IRSA); no static AWS keys.
- **Per-tenant master keys** (`tenant_keys`) enable crypto-shredding: disabling/scheduling deletion of a tenant's KMS key makes all its stored payloads unreadable. Calls that then need those payloads fail with `INTERNAL` (detail_code `KEY_UNAVAILABLE`). `config check` rejects `tenant_keys` unless `dek_scope` is `tenant` or `tenant_op`. Because nodes cache plaintext DEKs, shredding takes full effect only after the cached DEKs age out: bounded by `dek_cache.ttl` (default 5 min) for decryption and `dek_rotation.max_age` for encryption with an existing DEK; to make it immediate, nodes re-validate each cached DEK of a tenant-keyed scope with KMS (`Decrypt`) at most every `dek_cache.ttl` and drop it on failure [SD].
- A check of a tenant-keyed DEK that cannot reach KMS fails the need it came with, which is asked again within the call's deadline, and keeps the DEK and the time of its last check so that the next use checks again; a refusal retires the DEK on the encryption side and, on the decryption side, the plain DEK leaves the cache at `dek_cache.ttl` and is unwrapped again at the next open [SD] ([ADR 0576](../adr/0576-the-aws-kms-provider-sends-each-request-once-tells-a-refusal-from-an-outage-by-the-error-and-counts-each-request-by-operation-and-outcome.md)).
- The `aws-kms` provider is behind the cargo feature `aws-kms`, which the release binaries turn on; a node built without it refuses to start on `provider: aws-kms`, naming the feature [SD] ([ADR 0575](../adr/0575-the-aws-kms-provider-uses-the-sdks-default-tls-on-aws-lc-rs-because-ring-needs-a-legacy-stack-or-a-dependency-the-rules-do-not-allow.md)).
- KMS's automatic master-key rotation is transparent.
- Future providers (GCP KMS, Azure Key Vault, Vault Transit) implement the same trait.

## 27.4 Size limits

`max_request_bytes` / `max_response_bytes` (global default 1 MiB, per-op override, capped). Measured on the protobuf encoding before encryption. Larger requests → `REJECTED/PAYLOAD_TOO_LARGE` at the edge before any backend write; larger responses → `RESPONDER_FAILED/PAYLOAD_TOO_LARGE`. No large-blob offload (store blobs in object storage and pass URLs).

## 27.5 Retention minimization

- Request payloads (the call's init blob, shared by all attempts and broadcast branches): deleted when the call becomes terminal, because retries, redeliveries and later branches need them until then. (Queue entries hold no payload copies.) Admin inspection of a request payload is therefore possible only while the call is non-terminal [SD].
- Stream items: trimmed once read past; channels deleted shortly after completion.
- Results: kept for `result_retention` and, for idempotent ops with cached results, until the dedup record expires.
- Forwarded tokens and forward blobs: deleted when the call becomes terminal.
- Call records (metadata, outcome, no payloads) MAY be retained longer for the UI: `expires_at` covers that via `result_retention`; payload fields are deleted at their own earlier times [SD].
