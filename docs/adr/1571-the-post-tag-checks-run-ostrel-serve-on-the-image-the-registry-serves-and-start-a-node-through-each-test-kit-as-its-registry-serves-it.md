# 1571. The post-tag checks run `ostrel serve` on the image the registry serves and start a node through each test kit as its registry serves it

- Status: Accepted. Amends [1099](1099-the-released-image-is-proven-as-a-dev-node-by-the-example-tests-of-the-three-kits-and-the-row-that-asked-for-the-consumer-harness-to-start-its-nodes-from-it-is-narrowed-to-the-serve-command-of-the-released-image-which-no-check-runs.md): the check of the `serve` command that it says no check runs now exists
- Date: 2026-12-30

## Context

[ADR 1098](1098-the-post-tag-checks-fetch-what-each-registry-serves-into-the-directories-the-harness-takes-and-pull-the-image-first-so-that-an-answer-from-a-registry-is-what-a-green-says.md) runs the example tests of each test kit's source against the released image and four consumers built from the registries' files; [ADR 1099](1099-the-released-image-is-proven-as-a-dev-node-by-the-example-tests-of-the-three-kits-and-the-row-that-asked-for-the-consumer-harness-to-start-its-nodes-from-it-is-narrowed-to-the-serve-command-of-the-released-image-which-no-check-runs.md) records that nothing runs `ostrel serve` on the image the registry serves. Two gaps were left: that image's default command and mounted configuration, and the test kits as published, which were installed and imported but never made to start a node.

## Decision

1. **`check-released.sh serve`** pulls the image of the version, refuses one whose revision label is not the commit of the tag (the same first step as every other mode) and runs `scripts/image-test.sh <image> <version>` on it: the user, the missing shell, `ostrel serve` with a mounted configuration on a read-only filesystem, ready, drained by `SIGTERM`. The release workflow runs it in the job `released-serve` after `release`, on the `amd64` runner, so the `linux/amd64` variant the registry serves is run for the first time as the image of a tag.
2. **`check-released.sh kits`** pulls the image the same way and runs `probe-kit-python.sh`, `probe-kit-ts.sh` and `probe-kit-java.sh`. Each installs the kit of the version from its registry into an empty environment of its own (a virtual environment with `ostrel[testkit]==<version>`, a project with `@naharoo/ostrel-sdk` and `@naharoo/ostrel-testkit` at the exact version, a Gradle project in a new Gradle home that depends on `ostrel-testkit`), asserts the installed version, starts a node through the kit with `OSTREL_IMAGE` the released image and `OSTREL_BIN` unset, asserts that the kit says the node came from that image, and connects a client of the kit to it, which asks the node for a token. The `published` job runs it after the consumers.
3. The probes use the package managers and not `fetch_published.py`: their input is the registry's answer for one exact version in an environment that holds nothing, and the installed version is read back. They need no stub contract, so no second harness is built; what they prove beyond the loading of `check-published.sh` is that the published kit can start a node and that its client can reach it.

## Consequences

A kit package that loads and cannot start a node, and an image that runs as a `dev` node and not as `serve`, fail the tag's workflow. Both modes were run here against the published `0.2.2` and its image: the three probes started a node and connected, and `image-test.sh` passed on the image of the registry.

## Alternatives considered

- **Run the example tests of each kit against the published kit.** Their stubs and contract are the source's, so it is a second copy of the harness for three languages; a started node and a connected client show what the loading does not.
- **Fetch the kits with `fetch_published.py`.** The kits have no consumer that takes a directory; an exact version in a fresh environment, read back, leaves no cache to answer.
