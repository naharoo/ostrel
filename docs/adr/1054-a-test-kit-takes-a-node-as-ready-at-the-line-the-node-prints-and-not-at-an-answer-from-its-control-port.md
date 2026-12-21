# 1054. A test kit takes a node as ready at the line the node prints, and not at an answer from its control port

- Status: Accepted. Amends [1018](1018-the-typescript-test-kit-starts-the-node-itself-from-ostrel-bin-or-by-the-docker-command-line-and-is-ready-when-the-control-port-answers.md): readiness is the node's printed line, not a 200 from the control port. Amended by [1092](1092-a-container-kit-takes-a-container-as-ready-at-the-ready-line-and-then-when-each-of-its-published-ports-answers-a-request.md): a kit that runs a container also waits, after the line, for the published ports to answer a request
- Date: 2026-12-20

## Context

[Spec §30.10](../spec/30-sdks-codegen.md) requires each of the three container-based test kits to start a dev node and hand a test a configured client, and says nothing about how a kit knows the node is ready. Each kit therefore chose, and they chose differently: the Python kit waits for the node's `this node is ready` line ([ADR 0988](0988-the-python-test-kit-starts-a-node-behind-one-small-interface-a-binary-on-port-zero-or-an-image-on-the-two-fixed-ports-and-pushes-contracts-as-json-to-the-control-port.md)), the Java kit does the same ([ADR 1053](1053-the-java-test-kit-starts-a-node-through-testcontainers-or-a-binary-on-port-zero-and-pushes-contracts-as-json-to-the-control-port.md)), and the TypeScript kit polls `GET /api/v1/contracts` on the control port until it answers 200 ([ADR 1018](1018-the-typescript-test-kit-starts-the-node-itself-from-ostrel-bin-or-by-the-docker-command-line-and-is-ready-when-the-control-port-answers.md)). The end-to-end harness of the repository has waited on the line since before any of them. One requirement, two mechanics.

The two are not equivalent, and the difference is in the node rather than in taste. A node serves its control port and its data Listeners, **and only then waits for its contracts to load** before it marks itself ready and prints the line; the contracts are loaded for readiness once the follower has subscribed and synced, which is the moment a write to the Backend can no longer reach the node unnoticed. A 200 from `/api/v1/contracts` is therefore true of a node that is **not yet ready**, and specifically of one still syncing the very contracts that endpoint lists. A kit that pushes a contract in that window and calls the op has no rule saying its push was seen; what it has is a race whose failure names the push.

[ADR 1018](1018-the-typescript-test-kit-starts-the-node-itself-from-ostrel-bin-or-by-the-docker-command-line-and-is-ready-when-the-control-port-answers.md) rejected reading the node's output on the ground that "the banner or the logs" are "a format nobody promises". The objection is right about a promise that does not exist and wrong about what can be promised: the line is a stable message three readers already depend on, and nothing but this silence stops it from being normative.

## Decision

**A test kit takes a node as ready when the node prints `this node is ready`, and never earlier** — for a binary it runs and for a container alike. The message is normative: [§30.10](../spec/30-sdks-codegen.md) states it, and a change to it is a change to every kit, as a change to a config key is.

- No kit treats an answer from a data or control endpoint as readiness. An endpoint that serves is not a node that is ready, and the gap between them is the contract sync.
- A kit that cannot read a node's output has no rule here yet; it asks for one in an ADR rather than reaching for a probe.
- This decision is about **readiness only**. Where a kit learns the node's *ports* is untouched: the bound-port lines for a binary, the container runtime's answer for an image.
- The TypeScript kit keeps its probe until the row that replaces it is taken. It is working code, it is the one kit that reads no output today — it drives `docker` itself rather than a container library — and the change that decides a rule is not the change that rewrites a port. The row is in [`DEFERRED.md`](../DEFERRED.md) and is owned by M10.

## Consequences

Three kits and the end-to-end harness order on the same event, and it is the event itself rather than a proxy for it: the node says it is ready when it is ready, and a kit that waits for the line cannot start a test against a node still syncing its contracts. Both mechanics already fail fast on a node that exits first, so nothing is lost there.

The node's readiness line becomes a contract of its log output, which it was in practice for the Rust harness and the Python kit and now is in writing. A change to it breaks three kits loudly, at the start of every test that uses one, which is the right place for it to break.

Until M10 takes the row, the repository holds a decision one of its three kits does not follow. That is stated in the row, in [§30.10](../spec/30-sdks-codegen.md) and here, rather than being left for a reader to find by comparing two kits.

## Alternatives considered

- **Keep both mechanics and call the difference a language's business.** Rejected: readiness is a property of the node, not of a language, and the weaker mechanic can answer before the node is ready — a kit reporting a state it cannot see.
- **Make the probe normative and change Java and Python to it.** Rejected: it would standardise on the mechanic that can be early, discard the signal the node already publishes, and have every kit poll the endpoint whose own loading gates the readiness it is being read for.
- **A readiness endpoint on a port a kit can publish.** Rejected for the reason [ADR 0988](0988-the-python-test-kit-starts-a-node-behind-one-small-interface-a-binary-on-port-zero-or-an-image-on-the-two-fixed-ports-and-pushes-contracts-as-json-to-the-control-port.md) and [ADR 1018](1018-the-typescript-test-kit-starts-the-node-itself-from-ostrel-bin-or-by-the-docker-command-line-and-is-ready-when-the-control-port-answers.md) both record: a dev node refuses every non-loopback bind but the two a kit names, so the ops port that answers `/readyz` cannot be reached from outside the container. Changing that is a product decision about `ostrel dev`, not a test kit's to take.
