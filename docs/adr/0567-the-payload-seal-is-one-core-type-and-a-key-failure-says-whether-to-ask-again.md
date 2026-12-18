# 0567. The payload seal is one core type, and a key failure says whether to ask again

- Status: Accepted
- Date: 2026-12-16

## Context

Payload encryption envelopes the user data of a call in the core before it reaches the Backend. Several use
cases write or read such a field, and a call whose key cannot be had ends `INTERNAL`/`KEY_UNAVAILABLE`, but a
provider that could not be reached is worth asking again within the call's deadline while one that refused is
not. The key provider's error type did not say which.

## Decision

- `PayloadSeal` in `ostrel-core` is the one place a protected field is enveloped and opened. It wraps the DEK
  manager, derives the DEK scope from the provider's granularity, the call's tenant and the op, and passes a
  payload through unchanged without a provider. A forwarded token is sealed whenever a provider is configured;
  every other purpose only when the op's effective `encrypt_payloads` is true.
- Whether a stored payload is an envelope is decided by the call's stored policy, never by looking at its
  bytes: bytes that are not an envelope for their place are `Corrupt`, never read as plaintext.
- `ProviderError::Unavailable` is transient and `ProviderError::Refused` is final; `DekError::is_transient`
  is true for those and for a Backend that did not answer (`NotExecuted`, `Ambiguous`), and false for a missing
  or malformed DEK id and every other failure. `SealFailure::KeyUnavailable` carries that answer.
- The node builds the seal at start; a key document it cannot read or parse stops the start.

## Consequences

The retry within the deadline and the `KEY_UNAVAILABLE` outcome can be decided from the failure alone. A seal
uses a random nonce, so two sends of one admission differ in their sealed bytes: the admission must be built
once and resent unchanged, never rebuilt.
