# 0989. The Python example tests run only when asked, by the example script, and skip only where nothing could start a node and CI is not set

- Status: Accepted
- Date: 2026-12-19

## Context

M9 asks that each test kit runs its language's example tests against an image, and [ADR 0903](0903-a-test-kit-takes-its-node-from-ostrel-image-or-ostrel-bin-and-the-released-image-is-tested-after-the-tag.md) says which: the image built from the commit on a pull request, the released image after the tag. [ADR 0911](0911-the-polyglot-end-to-end-module-fails-where-a-toolchain-is-missing-in-continuous-integration-and-is-opt-in-by-an-environment-variable-elsewhere.md) says a suite that needs a toolchain fails in continuous integration where it is missing. The unit tests of the kit run in the gate of the SDK with no node; the example tests need one, and the gate must stay the same on a machine with Docker and without.

## Decision

- The example tests live in `sdks/python/tests/examples/`, are marked `example`, and the default `pytest` run deselects that marker (`-m "not example"` in `addopts`). `sdks/python/scripts/example-tests.sh` selects it (`-m example`).
- The script takes `OSTREL_IMAGE` if it is set; otherwise it uses `ostrel:<workspace version>` and builds it with `just dist` and `just image`, the steps of the release workflow, when no local image carries the revision label of `HEAD`. It unsets `OSTREL_BIN`, so the node is the image and no other, and it publishes nothing.
- Each test starts a node of its own through the `node` fixture. The fixture skips when `skip_reason` says nothing could start a node (no `OSTREL_BIN`, no `OSTREL_IMAGE`, no reachable Docker daemon) and `CI` is not set; with any source named, or `CI` set to a non-empty value, a node that cannot be started **fails** the test with the message of `NodeUnavailableError`.
- Until the responder side of the SDK exists, the example tests are those a caller and the control port alone can make: a contract pushed and pushed again, a call to an op nobody pushed, a call with no Responder, a request the contract cannot key, the status and the cancel of an unknown call. A test that registers a Responder takes the node's `config()` and `push` and is added with that side.

## Consequences

`just ready-python` needs no node and stays the same in every environment. A pull request runs the examples against the image of its commit; after the tag the same script runs with `OSTREL_IMAGE=ghcr.io/naharoo/ostrel:<version>`, or with the variable unset and the kit's own default.

The marker makes a test that forgets to be an example run in the gate and fail for want of a node, which is the loud direction.
