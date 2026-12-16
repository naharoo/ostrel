# 0462. The config is the only source of what an OTLP export sends, and an export follows no redirect

- Status: Accepted. Amends [0452](0452-the-headers-of-the-collector-are-a-secret-of-name-value-pairs.md), [0449](0449-the-otlp-exporter-is-built-in-the-binary-and-its-http-transport-rides-the-workspace-reqwest.md)
- Date: 2026-12-15

## Context

The locked `opentelemetry-otlp` 0.33.1 reads the environment in its builders. `OTEL_EXPORTER_OTLP_HEADERS` and the
traces variant are merged into the metadata or headers whatever the code set. The compression variables apply when no
compression is set, and the gzip and zstd features are off in this workspace, so the crate logs and ignores them. The
timeout, endpoint and protocol variables apply only when the code sets none, and the insecure variable only changes an
endpoint with no scheme. The crate reads no certificate variable. `reqwest` follows up to ten redirects and strips
only the standard credential headers from one that leaves the host.

## Decision

- The endpoint, protocol and timeout are always set explicitly; the config's endpoint carries a scheme, so the
  insecure variable changes nothing.
- The headers a request carries are replaced at the last step by those of the config: a gRPC interceptor sets the
  request's metadata to them, and the node's HTTP client sends the content type, its own `user-agent: ostrel/<version>`
  and the config's headers, and no other header. A compressed body is refused, since no compression is configured. The
  environment's headers therefore never leave the node, and the environment cannot make a node start or fail to start.
- The environment cannot be set in a test (`unsafe_code` is denied and a test sets no process-wide variable), so
  the tests give the interceptor and the client a request that carries what the environment would add, and an export
  through `span_exporter` shows what a collector is sent.
- The HTTP client follows no redirect; a 3xx is a refused export, as any non-2xx. A collector never needs to redirect an
  export, and a redirect would carry the secret headers and the spans to another host.
- A header is parsed once, at config load, for both protocols: the name must be a token, the value is
  percent-decoded as the OTEL header format has it, and both must be sendable as gRPC metadata and as an HTTP header. An
  entry that is not is refused by its number from 1, never showing its text; a header value is marked sensitive.

## Consequences

The claim of ADR 0452 that the format is that of `OTEL_EXPORTER_OTLP_HEADERS` is now true, including the percent
decoding. A value with a space or a comma is written percent-encoded. A collector that answers an export with a
redirect is refused, loudly in the log, not followed.
