# 0647. The HTTP edge hands the caller it identified to the admission

- Status: Accepted. Amends [0304](0304-a-caller-is-identified-before-the-content-type-and-the-text-of-a-credential-refusal-is-the-carriers.md)
- Date: 2026-12-18

## Context

The HTTP edge identifies the caller before it reads the content type and the body (ADR 0304), from the client
token and the user token. The admission then identified the same caller again from the same tokens, so each token
of an HTTP call was verified twice. One verification with the key set cached takes 24 to 52 microseconds.

## Decision

- `AdmissionRequest` gains `identified: Option<Caller>`. The HTTP edge sets it to the caller it identified; the
  admission takes it as it is and reads no token. The gRPC edge leaves it empty, and the admission reads its tokens
  as before; the tokens stay in the request either way, since the call keeps the client token and the forwarded
  user token.
- A refusal is still the edge's, counted once where it is decided (ADR 0509 is unchanged: a request ends at its
  first refusal).
- A token that lapses between the edge's identification and the admission, which is the time the body takes to
  arrive (bounded by `http.body_read_timeout`), is honoured for that call. The identification before the body is
  what the edge's other decisions for the call already rest on.

## Consequences

- Node CPU per HTTP call on Redis, median of seven runs: 856 to 725 microseconds (`docs/benchmarks/m7.md`).
- An embedding that builds an `AdmissionRequest` sets the member, or leaves it empty and has its tokens read.
