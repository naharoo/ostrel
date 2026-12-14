# 0312. A header a call takes once is read once, in one place, and `Accept` is a list

- Status: Accepted. Amends [0305](0305-the-edge-negotiates-media-types-by-accept-with-quality-and-answers-a-cross-origin-request-by-exact-origin.md)
- Date: 2026-12-13

## Context

[ADR 0305](0305-the-edge-negotiates-media-types-by-accept-with-quality-and-answers-a-cross-origin-request-by-exact-origin.md) fixes how `Content-Type` and `Accept` are read, but not what a repeated header means. Reading the first value of a repeated `Content-Type` judges a request the caller did not mean, while `Accept` is a list by its grammar.

This ADR amends [ADR 0305](0305-the-edge-negotiates-media-types-by-accept-with-quality-and-answers-a-cross-origin-request-by-exact-origin.md).

## Decision

1. **A header a call takes once is read once, in one place.** `Content-Type` sent twice is `400`, not read as its first value, and so is `Authorization` ([ADR 0304](0304-a-caller-is-identified-before-the-content-type-and-the-text-of-a-credential-refusal-is-the-carriers.md), [ADR 0311](0311-a-credential-header-the-caller-got-wrong-refuses-the-request-on-every-route.md)); the option and trace headers already were. All of them are read through `request_headers::once`. A doubled `Content-Type` is judged after the caller is identified, so an unauthenticated caller still learns nothing.
2. **`Accept` is a list**, so several `Accept` lines are read as one list and are not refused.

## Consequences

A repeated header is refused in one way, by one function. A caller who sends several `Accept` lines is negotiated with, not refused.
