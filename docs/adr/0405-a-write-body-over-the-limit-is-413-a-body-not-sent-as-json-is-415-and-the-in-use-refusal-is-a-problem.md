# 0405. A write's body over the limit is 413, a body not sent as JSON is 415, and the in-use refusal is a problem document

- Status: Accepted. Amends [0390](0390-a-bulk-cancel-names-what-it-cancels-counts-what-it-cancelled-and-stops-at-the-first-failure.md), [0392](0392-deleting-a-contract-is-refused-while-an-op-of-it-is-in-use-and-names-the-ops.md)
- Date: 2026-12-15

## Context

The two POSTs that read a command body read it whatever its content type, and answered an oversize body 400
"could not be read" where the contract push answers 413. The refusal of a contract deletion for ops in use was
answered with content type `application/json` where every other problem is `application/problem+json`.

## Decision

- A command body is read only when its content type is `application/json`, parameters such as a charset allowed;
  otherwise it is a 415 problem of type `urn:ostrel:control:unsupported-media-type`.
- A body over 64 KiB is a 413 problem of type `urn:ostrel:control:payload-too-large`.
- Both refusals are audited like every other refusal of the route.
- The in-use refusal of a contract deletion is `application/problem+json`.

## Consequences

- A client that posted a form or plain text to a command now learns why it was refused.
