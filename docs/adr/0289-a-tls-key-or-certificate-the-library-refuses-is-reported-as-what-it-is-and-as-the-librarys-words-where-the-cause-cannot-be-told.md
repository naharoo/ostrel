# 0289. A TLS key or certificate the library refuses is reported as what it is, and as the library's words where the cause cannot be told

- Status: Accepted. Amends [0282](0282-a-data-listener-with-tls-terminates-it-and-one-without-serves-plaintext-and-material-that-cannot-be-loaded-aborts-the-start.md)
- Date: 2026-12-13

## Context

Every error of building a listener's TLS configuration was reported as "the private key does not belong to the certificate", so a key of a kind the library cannot load (P-521, say) sent an operator looking at the wrong file.

## Decision

`KeyMismatch` is reported only when the library says the keys are inconsistent. A certificate the library cannot parse is `Rejected` at `tls.cert_file`; a key it cannot load is `Rejected` at `tls.key_file`; any other refusal is `Rejected` at the listener's `tls` section, since the file at fault is not known. `Rejected` carries the library's own description of the error, which names a class of failure and never what a file holds.

## Consequences

The wording of a `Rejected` reason is the TLS library's and changes with it; tests assert the key and the variant, not the words. The last case (a refusal that is neither) cannot be produced by any file, so it is not tested.
