# 1041. A port joins the matrix with two executable fixtures that speak one scripted contract on their command line and standard output

- Status: Accepted
- Date: 2026-12-19

## Context

[ADR 1040](1040-the-cross-language-matrix-is-the-product-of-a-language-table-and-the-exchanges-and-every-cell-carries-a-verdict.md) makes a language a row of a table and two fixture executables. This decision is the shape of those two executables: it is what a port implements, and the matrix can only compare a Java caller with a Python responder if every port answers the same way.

The conformance harness of package 9b drives an SDK against a scripted node over a line protocol of its own. The matrix is the opposite experiment: a real SDK against a real cluster, where the thing under test is that two runtimes agree on the wire. It therefore needs no scripting protocol, only a process that performs one exchange and says what it saw.

## Decision

Each port provides two **executable files**, built by that language's own gate at `sdks/<language>/fixtures/caller` and `sdks/<language>/fixtures/responder`, which the matrix looks at by itself and which a variable `OSTREL_POLYGLOT_<LANGUAGE>_CALLER` or `OSTREL_POLYGLOT_<LANGUAGE>_RESPONDER` overrides ([ADR 1042](1042-a-port-s-fixtures-are-found-at-a-path-the-matrix-knows-so-a-port-that-builds-them-and-leaves-its-row-in-the-register-fails.md)) ([ADR 0911](0911-the-polyglot-end-to-end-module-fails-where-a-toolchain-is-missing-in-continuous-integration-and-is-opt-in-by-an-environment-variable-elsewhere.md)). A runtime that needs an interpreter or a launcher ships a small executable script at that path; the matrix starts the file and adds arguments, and never knows the toolchain.

Both fixtures speak `acme.orders.v1` ([ADR 0910](0910-the-example-contracts-live-in-proto-examples-which-no-language-owns.md)), the contract every port already generates its goldens from, through the stubs of its own SDK. Standard output carries the fixture's lines and nothing else, one per line; everything else, including every diagnostic, goes to standard error. A fixture that cannot do what it was asked exits non-zero and says why on standard error.

### The responder fixture

`<fixture> --endpoint <url> --client-id <id> --secret <secret> --group <name>`

It registers one Session in `--group` with capacity 4, serving the five ops below, and prints `ready` on standard output once the node holds every registration, or `not ready: <reason>` and exits non-zero if it cannot. It drains and exits 0 on `SIGTERM`. It prints no other line.

Every answer carries the responder's own SDK name — the `ostrel-sdk` name of [ADR 0918](0918-the-sdk-name-and-version-of-the-header-and-of-the-hello-agree-in-every-sdk-and-a-harness-scenario-pins-it.md), written `<sdk>` below — so that a cell served by another runtime fails:

| Op | Given | Answers |
|---|---|---|
| `Orders/Create` | `CreateOrderRequest` | `CreateOrderResponse { order_id: "<request order_id>@<sdk>" }` |
| `Feed/Watch` | `CancelOrderRequest` whose `order_id` is a count | that many `OrderEvent { order_id: "<sdk>", status: "<index from 0>" }`, then ends |
| `Feed/Sync` | a stream of `OrderEvent` | `Digest { events: <how many it read> }` |
| `Feed/Chat` | a stream of `OrderEvent` | one `OrderEvent { order_id: "<sdk>", status: "<the item's status in upper case>" }` for each item read, and ends when the caller's direction ends |
| `Notices/Announce` | `Total` | `Total { value: <request value> + 1 }` |

### The caller fixture

`<fixture> --endpoint <url> --client-id <id> --secret <secret> --exchange <name>`

It performs the one exchange, prints its transcript on standard output and exits 0. The five exchanges, their calls and their exact transcripts:

| `--exchange` | Call | Transcript |
|---|---|---|
| `request-response` | `Orders/Create { order_id: "matrix-1", sku: "matrix-sku", quantity: 1 }` | `response matrix-1@<sdk>` |
| `request-stream` | `Feed/Watch { order_id: "3" }` | `item <sdk> 0`, `item <sdk> 1`, `item <sdk> 2`, `end` |
| `stream-request` | `Feed/Sync` with three items `{ order_id: "up", status: "0" \| "1" \| "2" }`, then a half-close | `digest 3` |
| `channel` | `Feed/Chat` with two items `{ order_id: "up", status: "a" \| "b" }`, then a half-close | `item <sdk> A`, `item <sdk> B`, `end` |
| `broadcast` | `Notices/Announce { value: 7 }` | one `branch <group> 8` per branch result, **sorted by group name**, then `end` |

`<sdk>` in a transcript is the SDK name the *responder* sent, which the caller reads from the payload it was answered with: the caller never knows the responder's language, it repeats what it was told. The sort of the branch lines is the caller's, so that a transcript does not depend on the order branches completed in.

A call is made with a timeout of ten minutes, out of reach of any wait of a scenario, so that a cell fails by its transcript and never by a deadline the harness chose.

### What the matrix adds

The harness starts one responder fixture per group, waits for each `ready`, then runs one caller process per exchange, reads its transcript after it exited and its output reached end of stream, and compares the transcript exactly. Nothing in the fixtures is specific to the language on the other side: a fixture never learns who it is talking to.

## Consequences

A port joins the matrix with two small programs and no knowledge of the harness, and the fixtures are useful to a reader as the smallest complete example of that SDK as a caller and as a responder. The contract is narrow on purpose: one contract, five exchanges, one line protocol in one direction. Anything a later stage needs from a fixture (a stamped version, a second group, an idempotency key) is a new argument with a default, which a port adds when the stage that needs it lands.

The responder's identity travels in the payload rather than in a header, because the caller fixture must be able to print it without reading transport metadata in five languages. It costs one field of meaning in the example contract's messages; `Notices/Announce` has no string field, so a broadcast cell is tied to its responders by the groups the harness started them in and not by the payload.

## Alternatives considered

- **One long-lived fixture per role, driven by a line protocol.** It would let one process serve several exchanges and would reuse 9b's driver shape, at the cost of a scripting protocol in four languages, with its own framing, errors and shutdown. A one-shot caller is a process start per exchange and no protocol at all.
- **A contract of the matrix's own.** It would make the scripts tidier (a string field in every message), but it would add a sixth contract that every port must generate stubs for, for no behaviour the orders contract lacks.
