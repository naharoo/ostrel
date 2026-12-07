# 0133. The roadmap after M2, rescoped

- Status: Accepted. Amends [0019](0019-milestones.md) and [0026](0026-workspace-build-and-toolchain.md)
- Date: 2026-12-07

## Context

[ADR 0019](0019-milestones.md) ordered the product into five milestones. A survey of the code and the spec with M2 in progress found that the milestones after it are cut badly:

- M3 joins streaming, which changes the wire, to three more SDKs, which need the wire to have stopped changing. An SDK written beside the streaming frames is rewritten with them, three times over, and the HTTP edge, user tokens and payload encryption are still ahead of it.
- The span id decision ([`DEFERRED.md`](../DEFERRED.md), [ADR 0085](0085-observability-in-m1-what-is-measured-what-is-logged-and-what-waits.md)) is in no milestone, and each milestone that adds records makes it dearer.
- [§16](../spec/16-streaming.md) and [§23](../spec/23-edge-grpc.md) leave three points of a stream open: whether the `CallHeader` payload is item 1 and counts against the grant, the byte side of the initial grant, and who numbers a half-close.

The maintainer approves the scope of each remaining milestone in turn; this record grows with each approval.

## Decision

- **M3 is streaming, for Rust only.** Its scope and acceptance are in [§31](../spec/31-milestones.md). It starts by settling the span id question and the three open points of a stream, each in its own ADR. Capability negotiation stays in M3, because streaming is the first feature a caller can lack.
- **The Java, TypeScript and Python SDKs, their codegen and test kits, and the mixed-version matrix are the last milestone**, after every milestone that can still change a frame. The `sdks/*` directories are created when that milestone starts.
- M3 emits no span and exports none: it only decides where a span id comes from.

## Consequences

- Only the Rust SDK exists until the last milestone, so goal G6 is met last.
- A second runtime no longer tests the protocol early; until then the raw-frame client and the relay of `ostrel-e2e` are the only readers of the wire that are not the Rust SDK.
- The mixed-version matrix waits for a second SDK version to exist.
- M4 and M5 keep the scope of [ADR 0019](0019-milestones.md) until each is rescoped here.
