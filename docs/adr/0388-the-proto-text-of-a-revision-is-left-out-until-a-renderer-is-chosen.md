# 0388. The `.proto` text of a revision is left out until a renderer is chosen

- Status: Accepted. Amended by [0599](0599-the-proto-text-of-a-revision-is-printed-from-its-descriptors-by-a-renderer-of-the-registry.md)
- Date: 2026-12-14

## Context

The spec lists rendered `.proto` text, regenerated from descriptors, in the contract and revision details.
`prost-reflect` and `protox` in the workspace read and compile `.proto` but do not print descriptors back as
source, and printing every construct a contract may use (options and Ostrel extensions, oneofs, maps, nested
types, reserved ranges, services with streams) faithfully is more than a small renderer.

## Decision

The details do not carry the text yet; no dependency is added for it. A `DEFERRED.md` row names the gap.

## Consequences

`ostrel ctl` and the UI show a contract by its ops and fields until the text exists.
