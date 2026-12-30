# 1099. The released image is proven as a dev node by the example tests of the three kits, and the row that asked for the consumer harness to start its nodes from it is narrowed to the `serve` command of the released image, which no check runs

- Status: Accepted. Amended by [1571](1571-the-post-tag-checks-run-ostrel-serve-on-the-image-the-registry-serves-and-start-a-node-through-each-test-kit-as-its-registry-serves-it.md)
- Date: 2026-12-21

## Context

`docs/DEFERRED.md` held the row "A consumer's nodes started from the image": the consumer harness copies the `ostrel` binary out of the image and runs three nodes as host processes, so the image's filesystem, user, environment and default configuration were never a node's, and the image could run as a binary and fail as a container without any harness noticing. It assigned the decision to M10h: prove the released image as a node, or keep the row.

## Decision

The consumer harness keeps running the binary the image carries, and the row is **narrowed, not closed**.

**What is proven, and by what.** Each of the three test kits starts the **image** as a container, through its entrypoint, as its user, on its filesystem, and waits for the line the node prints, then calls through the published port; each has a test that says the node was started from the image it was told to and not from a binary or another image. Run against `ghcr.io/naharoo/ostrel:0.1.0`, pulled from ghcr.io and carrying the revision of the tag `v0.1.0`: Python 11 passed, TypeScript 14 passed, Java 12 passed. A missing library, a wrong user, a broken entrypoint or a missing `dev` subcommand fails every one of them before a call is made, and the post-tag jobs of [ADR 1098](1098-the-post-tag-checks-fetch-what-each-registry-serves-into-the-directories-the-harness-takes-and-pull-the-image-first-so-that-an-answer-from-a-registry-is-what-a-green-says.md) run them after every tag.

**What the kits do not prove.** They do not start the image with its default command. All three replace the command with `dev --data-bind 0.0.0.0:<port> --control-bind 0.0.0.0:<port>` (the Python kit in `_container.py`, the Java kit through `DevNodeProtocol.containerCommand()`, the TypeScript kit in `containerRunArguments`), while the image's command is `serve`. So `ostrel serve`, its default and its mounted configuration, and Redis reached from inside a container, are not exercised by any kit on any image. An earlier version of this decision said the kits run the image "with the image's default configuration" and that an entrypoint that ignores it fails every one of them; that was false and is removed.

**What covers `serve`, before the tag and not after it.** `scripts/image-test.sh` (the `image-test` job of the release workflow, which the release job needs) runs `ostrel serve` in a container of the image built from the same `dist` binaries (their `SHA256SUMS` checked), for the architecture of the runner and for `linux/arm64` under emulation, on a read-only filesystem, as 65532, with a mounted configuration, waits for `/readyz`, and drains it with a `SIGTERM`; the kind acceptance runs the image of the commit on a cluster. Both run the image built before the tag and not the image the registry serves after it.

**Why a row survives.** The image the registry serves after the tag is not run with `serve` by anything, and the check that would do it exists: `scripts/image-test.sh` takes an image and a version. The row records exactly that, and the harness limits that stand beside it (the `linux/amd64` variant of the released image, which the post-tag jobs run on `amd64` runners and no run has yet seen, since the runs here were of the host's `linux/arm64`; and a consumer on a host that is not Linux, which cannot run the image's Linux binary). Three nodes of a consumer as containers on a network shared with Redis would still prove nothing about the image that `image-test.sh` does not, since the nodes of a cluster are one image three times; that part of the original row is dropped.

## Consequences

`DEFERRED.md` replaces the row with the two it leaves: `serve` on the released image, and a consumer on a host that is not Linux. What would close the first: a post-tag job that runs `scripts/image-test.sh` on the pulled image.

## Alternatives considered

- **Close the row on the kits alone.** Their evidence does not reach `serve`; closing it would repeat the claim this decision corrects.
- **Keep the original row.** It asked for a cluster of container nodes in the shared harness, two days of work whose gain over `image-test.sh` on the released image is nil.
