# 0311. A credential header the caller got wrong refuses the request on every route, and a public listener does not read `Ostrel-On-Behalf-Of`

- Status: Accepted. Amends [0304](0304-a-caller-is-identified-before-the-content-type-and-the-text-of-a-credential-refusal-is-the-carriers.md)
- Date: 2026-12-13

## Context

[ADR 0304](0304-a-caller-is-identified-before-the-content-type-and-the-text-of-a-credential-refusal-is-the-carriers.md) identifies the caller before the content type and says that on a listener that does not require client auth `Ostrel-On-Behalf-Of` is not read. The first stage-2 build read `Ostrel-On-Behalf-Of` as "no user" outside `invoke` when it was malformed, so a cancel by key whose user token was mangled acted in the scope of the client alone, and answered `400` to a malformed one on a public listener against that decision.

This ADR amends [ADR 0304](0304-a-caller-is-identified-before-the-content-type-and-the-text-of-a-credential-refusal-is-the-carriers.md).

## Decision

1. **A credential header the caller got wrong refuses the request on every route.** `Ostrel-On-Behalf-Of` on a listener that requires client auth that is not exactly one `Bearer <token>` (malformed, empty, or sent twice) is `400` on `invoke` and on the four call-resource routes alike. A header the caller got wrong never widens what a request can reach. An `Authorization` that is sent twice is `400` on both kinds of listener, before any token is judged.
2. **On a listener that does not require client auth `Ostrel-On-Behalf-Of` is not read**, whatever it holds.

## Consequences

A cancel by key with a mangled user token is refused instead of acting in the scope of the client alone. A public caller that sends `Ostrel-On-Behalf-Of` is served, not refused.
