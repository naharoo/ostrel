# 0806. The plaintext data key the AWS SDK returns is in a buffer this code cannot clear, and the limit is documented and accepted

- Status: Accepted
- Date: 2026-12-19

## Context

The AWS KMS provider copies the plaintext data key into a zeroizing type, but the response buffer of the SDK (`Blob`) is not zeroized and cannot be from outside the SDK. The key may stay in freed heap memory of a node until overwritten, as in any process that holds a decrypted secret.

## Decision

- Nothing is done in this code until the SDK offers a way to clear its response; the limitation is accepted and written where an operator reads about encryption (`docs/guide/operations.md`, "What payload encryption leaves in a node's memory").
- The spec sentence that the cached plaintext key is zeroized on eviction describes the copy this code owns; the limit above is its qualification and does not change a guarantee of the spec: no plaintext of a protected field reaches the Backend, which is proved by scanning what the Backend holds.
- The row is deleted.

## Consequences

An operator who has a threat model that includes reading a node's freed heap knows to treat the node's memory as holding data keys. The Backend never holds one in the clear.
