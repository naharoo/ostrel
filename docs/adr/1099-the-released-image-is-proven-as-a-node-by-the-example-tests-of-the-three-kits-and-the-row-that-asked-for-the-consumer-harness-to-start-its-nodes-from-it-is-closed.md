# 1099. The released image is proven as a node by the example tests of the three kits, and the row that asked for the consumer harness to start its nodes from it is closed

- Status: Accepted
- Date: 2026-12-21

## Context

`docs/DEFERRED.md` held the row "A consumer's nodes started from the image": the consumer harness copies the `ostrel` binary out of the image and runs three nodes as host processes, so the image's filesystem, user, environment and default configuration were never a node's, and the image could run as a binary and fail as a container without any harness noticing. It assigned the decision to M10h: prove the released image as a node, or keep the row.

## Decision

The row is closed, and the consumer harness keeps running the binary the image carries.

The evidence is the three test kits. Each starts the **image** as a container, through its entrypoint, as its user, with the image's default configuration and filesystem, waits for the line the node prints, and calls through the published port; each has a test that says the node was started from the image it was told to and not from a binary or another image. Run against `ghcr.io/naharoo/ostrel:0.1.0`, pulled from ghcr.io and carrying the revision of the tag `v0.1.0`: Python 11 passed, TypeScript 14 passed, Java 12 passed. A missing library, a wrong user or an entrypoint that ignores its default configuration fails every one of them before a call is made; that is the failure the row feared, and it now has an observer that runs after every tag.

What the row would still have bought is smaller than its two days in the shared harness: the three nodes of a consumer as containers on a network shared with Redis, which would prove nothing about the image that three kit nodes do not, since the nodes of a cluster are one image three times and the harness's Redis is the same Redis. Not proven, and not claimed: a cluster of nodes of the **released** image on Redis (the kind acceptance runs the image of the commit, with the same `Dockerfile`, before a tag), the `linux/amd64` variant of the released image (the runs here were of the host's `linux/arm64`; CI runs the example tests on `amd64`), and a consumer on a host that is not Linux, which the harness still cannot run because it executes the image's Linux binary on the host.

## Consequences

`DEFERRED.md` loses the row. The post-tag jobs of [ADR 1098](1098-the-post-tag-checks-fetch-what-each-registry-serves-into-the-directories-the-harness-takes-and-pull-the-image-first-so-that-an-answer-from-a-registry-is-what-a-green-says.md) are the observer. What would reopen it: a defect that the kit nodes pass and a clustered container fails, as a new row with that defect as its evidence.

## Alternatives considered

- **Keep the row, narrowed.** It would name a cluster of released-image containers on Redis, which no failure so far points at and which the kind acceptance exercises for the image of the commit; a row without an observer or a defect to point at would wait out of caution.
