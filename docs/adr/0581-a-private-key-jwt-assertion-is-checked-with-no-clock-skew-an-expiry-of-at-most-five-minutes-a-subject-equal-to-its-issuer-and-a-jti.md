# 0581. A private_key_jwt assertion is checked with no clock skew, an expiry at most five minutes ahead, a subject equal to its issuer and a jti

- Status: Accepted. Amended by [0671](0671-an-iat-of-a-client-assertion-may-be-ten-seconds-ahead-of-the-nodes-clock-and-nothing-else-gets-leeway.md), [0672](0672-the-url-a-listener-serves-the-token-endpoint-at-is-an-audience-of-a-client-assertion-beside-the-endpoint-and-the-issuer.md)
- Date: 2026-12-16

## Context

The spec fixes `iss = sub = client_id`, `aud` the token endpoint URL or the issuer, `exp` at most five minutes in the future and a required `jti`. It leaves open the clock skew, whether five minutes is inclusive, what a `client_id` parameter must equal, and how an assertion is routed when federation also takes assertions at the same endpoint.

## Decision

- No clock skew: the Client signs the assertion for this request, so there is no issuer clock to forgive. An assertion is expired from the second of its `exp`, and one whose `nbf` or `iat` is ahead of the node's clock is refused.
- An `exp` exactly five minutes ahead is accepted, one second more is refused (`LifetimeTooLong`).
- `aud` is a string or a list holding the token endpoint URL or the issuer, compared exactly; `sub` must be present and equal to `iss`; `jti` must be a non-empty string.
- A `client_id` parameter, when sent, must equal the issuer of the assertion.
- Order: the Client is found by `iss` (unknown, disabled or without the method is refused) before any key is fetched; the algorithm is checked before the keys are fetched, `none` and the HMAC algorithms being refused as everywhere; the signature before any claim; the `jti` is looked at last.
- An assertion whose `iss` names a federation entry is a federated assertion; any other is a `private_key_jwt` assertion. Federation wins where a Client id equals a trusted issuer.
- Every refusal is `invalid_client`, undescribed, and counts as an invalid credential.

## Consequences

A Client with a clock far ahead of Ostrel's has its assertions refused, and the fix is its clock, not a tolerance. An assertion is never described to its sender, as for every other credential.
