# 0452. The headers of the collector are a secret of name=value pairs

- Status: Accepted. Amended by [0462](0462-the-config-is-the-only-source-of-what-an-otlp-export-sends-and-an-export-follows-no-redirect.md)
- Date: 2026-12-15

## Context

`observability.otlp.headers` is a secret reference (`headers_env` or `headers_file`); §7 gives its value no format.

## Decision

The value is `name=value` pairs separated by commas, each split at its first `=`, as OTEL_EXPORTER_OTLP_HEADERS spells
them; a trailing empty entry is ignored. A node that cannot read the reference, or finds an entry that is not a valid
`name=value`, refuses to start, saying which entry and never showing a header's text. They are sent as gRPC metadata or
HTTP headers.

## Consequences

A node never starts exporting without the credentials its operator named.
