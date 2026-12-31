# 0903. A test kit takes its node from OSTREL_IMAGE or OSTREL_BIN, and the released image is tested after the tag

- Status: Accepted
- Date: 2026-12-19

## Context

The Java, TypeScript and Python test kits start `ostrel dev` ([§30.10](../spec/30-sdks-codegen.md)) from a container, or from a local binary when `OSTREL_BIN` is set, and M9's acceptance asks that each runs its example tests against "the released image". No released image of the version under test exists until the maintainer pushes the tag: `ghcr.io/naharoo/ostrel:<version>` is published by the tag ([ADR 0534](0534-a-tag-v-version-publishes-the-image-and-the-two-binaries-nothing-publishes-latest.md)).

## Decision

A test kit takes its node from, in this order, `OSTREL_BIN` (a local binary, run as `ostrel dev`), `OSTREL_IMAGE` (a container image reference), and otherwise `ghcr.io/naharoo/ostrel:<the SDK's own version>`, the released image of the version the SDK was published with. A kit that cannot start the node says which of the three it tried and why it failed, and never falls back to another.

On a pull request the continuous integration builds the image of the commit (`just dist` and `scripts/image.sh`, the steps of the release workflow) and runs each test kit's example tests with `OSTREL_IMAGE=ostrel:<version>`. After the tag, a post-release job runs them against the published image with the variables unset, which is the clause as the spec states it.

## Consequences

A kit's default is the one a user's CI gets, and the commit's own image is tested before a release exists. The clause "against the released image" is fully proven only after the first tag, and [`docs/milestones/M9.md`](https://github.com/naharoo/ostrel/blob/74220eb99/docs/milestones/M9.md) says so beside the clause.
