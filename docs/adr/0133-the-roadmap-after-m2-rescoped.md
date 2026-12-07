# 0133. The roadmap after M2, rescoped

- Status: Accepted. Amends [0019](0019-milestones.md) and [0026](0026-workspace-build-and-toolchain.md)
- Date: 2026-12-07

## Context

[ADR 0019](0019-milestones.md) ordered the product into five milestones. A survey of the code and the spec with M2 in progress found that the milestones after it are cut badly:

- M3 joins streaming, which changes the wire, to three more SDKs, which need the wire to have stopped changing. An SDK written beside the streaming frames is rewritten with them, three times over, and the HTTP edge, user tokens and payload encryption are still ahead of it.
- M4 joins the HTTP edge, the largest piece of work left, to user tokens and tenancy, which `ostrel-auth` already implements and the data plane only has to be given: a public listener can be real long before an HTTP listener exists. Visibility labels, servability, exposure and custom metadata, which [ADR 0019](0019-milestones.md) gave M4, are already served on gRPC.
- A listener's `max_connections`, `max_concurrent_streams_per_connection` and `keepalive` are validated and applied by nothing, which matters once a listener is public.
- Spans, OTLP export, the release artefacts of [§4.3](../spec/04-repository-crates-build.md) and `deploy/examples/` are in no milestone at all.
- The span id decision ([`DEFERRED.md`](../DEFERRED.md), [ADR 0085](0085-observability-in-m1-what-is-measured-what-is-logged-and-what-waits.md)) is in no milestone, and each milestone that adds records makes it dearer.
- [§16](../spec/16-streaming.md) and [§23](../spec/23-edge-grpc.md) leave three points of a stream open: whether the `CallHeader` payload is item 1 and counts against the grant, the byte side of the initial grant, and who numbers a half-close.

The maintainer approved the scope of each remaining milestone in turn. M2 keeps its approved plan.

## Decision

- **M3 is streaming, for Rust only.** Its scope and acceptance are in [§31](../spec/31-milestones.md). It starts by settling the span id question and the three open points of a stream, each in its own ADR. Capability negotiation stays in M3, because streaming is the first feature a caller can lack.
- **The Java, TypeScript and Python SDKs, their codegen and test kits, and the mixed-version matrix are the last milestone, M8**, after every milestone that can still change a frame. The `sdks/*` directories are created when it starts. It begins with a protocol conformance harness no language owns, which the spec did not have: the frame sequences a runtime must produce and accept are written once and every runtime, the Rust one first, is run against them.
- M3 emits no span and exports none: it only decides where a span id comes from.
- **M4 is users, tenancy and a hardened gRPC edge**, with no HTTP: scope and acceptance in [§31](../spec/31-milestones.md). It settles two points in ADRs of its own, in the direction the maintainer approved: a listener with `accept_user_auth` off refuses a call that carries a user token, and callers with no client identity share one quota counter instead of escaping a quota keyed by who calls.
- A forwarded user token is stored unencrypted for the life of its call until payload encryption exists, and a node says so at startup when an op sets `forward_token`.
- **M5 is the HTTP edge**, whole: scope and acceptance in [§31](../spec/31-milestones.md). It comes after streaming, so request-stream over SSE is built with the rest of the listener and not after it, and it starts by settling in one ADR the points [§24](../spec/24-edge-http.md) leaves open. It also serves the OAuth routes on the control port, which [ADR 0071](0071-minimal-control-port-contract-check-and-push.md) describes and no node does.
- **M6 is operations**: what it takes to run, inspect and ship a cluster. Scope and acceptance in [§31](../spec/31-milestones.md). It takes from the former M5 the Admin API, the audit log, `ostrel ctl` and the full metrics set, and adds what no milestone owned: the spans, OTLP export and exemplars, `log_payloads`, revision retention, and the release (static binary, image, workflow, example manifests, operations guide).
- **M7 is security and the UI**: payload encryption (static, then `aws-kms`), payload inspection, `private_key_jwt`, the UI and MCP. Scope and acceptance in [§31](../spec/31-milestones.md). It comes after M4, because per-tenant keys need tenants, after M3, because stream items are encrypted, and after M6, because inspection and the UI's actions are the audited Admin API. Its two halves, encryption and the UI, share no code and may be built side by side.
- The Rust SDK is published with the other SDKs, in M8, under one version scheme.

## Consequences

- The roadmap is M1 to M8: core loop, reliability, streaming, users and tenancy, the HTTP edge, operations, security and the UI, polyglot SDKs.
- An ADR written before this one names the milestones of [ADR 0019](0019-milestones.md): its "M3" for the other SDKs is M8, its "M4" is M4 for users and tenancy and M5 for HTTP, and its "M5" is M6 for the control plane, the audit log and the metrics and M7 for payload encryption, `private_key_jwt`, the UI and MCP.
- Only the Rust SDK exists until M8, so goal G6 is met last.
- A second runtime no longer tests the protocol early; until then the raw-frame client and the relay of `ostrel-e2e` are the only readers of the wire that are not the Rust SDK.
- The mixed-version matrix waits for a second SDK version to exist.
- User tokens are first proved through the gRPC edge, so the HTTP edge starts on an identity path that is already tested end to end.
