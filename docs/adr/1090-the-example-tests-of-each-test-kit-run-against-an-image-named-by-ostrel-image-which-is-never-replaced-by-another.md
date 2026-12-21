# 1090. The example tests of each test kit run against an image named by OSTREL_IMAGE, which is never replaced by another

- Status: Accepted
- Date: 2026-12-21

## Context

The acceptance clause that each test kit runs its language's example tests against the image of the commit, and later against the released image, needs one entry point shape, the same in three languages, so that a run against a released image changes the image and nothing else. A recipe that quietly starts a node some other way (a binary, a node already running, a previously pulled image, `latest`) would be green while proving nothing about the image.

## Decision

- `scripts/example-image.sh` names the image. When `OSTREL_IMAGE` is set it prints it as written, never looking it up, so a reference that does not exist stays one; set and empty is refused. When it is unset it prints `ostrel:<workspace version>`, built from this commit by `just dist` and `just image` unless an image of that name already carries this commit's revision label and the working tree has no changes (the label says `HEAD` for an image built from a tree with changes, so such a tree builds again). The build is given `IMAGE` and `REVISION` itself, so a caller's variables cannot tag another name, and the label is read again after the build: the script fails where it is not `HEAD`. `just example-image-test` tests these paths against stand-ins for `docker` and `just`, and runs before each of the three recipes.
- Each kit's script (`sdks/python`, `sdks/ts`, `sdks/java`, each `scripts/example-tests.sh`) takes the image from it, exports it as `OSTREL_IMAGE`, unsets `OSTREL_BIN`, and runs the suite. The recipes are `just example-tests-python`, `example-tests-ts` and `example-tests-java`.
- Each suite carries tests for the image that does not exist: the kit fails with an error that names `OSTREL_IMAGE` and the reference, a missing `OSTREL_BIN` does not fall through to the image, and an empty `OSTREL_IMAGE` is refused; and a test that the node came from the image `OSTREL_IMAGE` names. The Python suite had none of these until a later change, and its missing-image test was seen red by running the kit against a fixed image whatever it is told. The recipes of TypeScript and Java were shown red against `ostrel:no-such-image` before they were written, and the output is in the test commit.
- CI runs one job per language, with no `continue-on-error` and no `if:`; the Python and TypeScript and Java jobs each build the image of the commit on the runner.

## Consequences

A run against a released image is `OSTREL_IMAGE=ghcr.io/naharoo/ostrel:<version> just example-tests-<language>` and nothing else changes. An image that is named and exists locally under a stale build is used as named: the label check applies only to the default name. Where Docker is the host's (the dev container has no `docker`), the TypeScript and Java recipes run on the host.
