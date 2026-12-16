# 0449. The OTLP exporter is built in the binary, and its HTTP transport rides the workspace reqwest

- Status: Accepted. Amended by [0462](0462-the-config-is-the-only-source-of-what-an-otlp-export-sends-and-an-export-follows-no-redirect.md)
- Date: 2026-12-15

## Context

`opentelemetry-otlp` 0.33 builds its HTTP transport on `reqwest` 0.13 and, by default, its blocking client. The
workspace uses `reqwest` 0.12. The core and the edges must gain no telemetry dependency.

## Decision

`opentelemetry`, `opentelemetry_sdk` and `opentelemetry-otlp` are dependencies of `ostrel` only, with the features
`trace`, `grpc-tonic`, `http-proto` and the `ring` and native-roots TLS of `tonic`; no metrics, no logs, no blocking
client, nothing that builds C. The HTTP exporter is given an `HttpClient` of our own over the workspace's `reqwest`
0.12 (bounded in time and in the 4 MiB it reads of an answer), so the lock file gains no second `reqwest`. An
HTTP endpoint is the base URL and `/v1/traces` is appended; a gRPC endpoint is used as written, with TLS for `https`.
`ostrel-sdk` takes the API crate only. The test collector lives in `ostrel-testkit` behind the feature `collector`, so
`ostrel` and `ostrel-e2e` both reach it.

## Consequences

Upgrading the OpenTelemetry crates is the one place the exporter's API is touched. The `opentelemetry-proto` crate
(with `gen-tonic`) is a dependency of the testkit only.
