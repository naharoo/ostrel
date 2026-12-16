# 0572. The custom metadata of a call is sealed whole where the call is admitted and opened where it is delivered

- Status: Accepted
- Date: 2026-12-16

## Context

Custom metadata is stored user data and has its own envelope purpose, `metadata`. It travels in the call record as an
encoded `CallMetadata` and is handed to a Responder in the claimed invocation, so it follows the path of the request, the
forward blob and the forwarded token.

## Decision

- The encoded `CallMetadata` of a call is sealed as one payload with purpose `metadata`, in the admission step that
  seals the other fields of the call record, so that a key failure refuses the call with the others and writes nothing.
  Keys and values are both inside the envelope.
- It is sealed whenever the call's policy encrypts, including when it holds no entry: the claim then always finds an
  envelope, and a stored metadata that is no envelope is `PAYLOAD_CORRUPT` like any other field.
- It is opened by the step that opens the claimed invocation, with the same `KEY_UNAVAILABLE` retry and the same endings.
- Its row in the enumeration of protected fields is `Sealed` through the admission.

## Consequences

An op that encrypts no longer lets the Backend read the metadata keys. The Backend never reads metadata for a decision,
so nothing else changes.
