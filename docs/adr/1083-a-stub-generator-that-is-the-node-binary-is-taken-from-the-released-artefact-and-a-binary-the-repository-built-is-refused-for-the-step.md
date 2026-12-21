# 1083. A stub generator that is the node binary is taken from the released artefact, and a binary the repository built is refused for that step

- Status: Accepted
- Date: 2026-12-21

## Context

[ADR 1081](1081-a-consumer-counts-only-if-its-resolution-and-its-stubs-read-back-as-the-release-s-and-no-path-link-editable-or-workspace-source-can-pass.md) requires a consumer's stubs to come from the installed generator. For Rust that is the published crate `ostrel-codegen`, an artefact of the release that the consumer resolves from the local index like any other.

The other three languages have no such artefact. `sdks/ts/packages/sdk/package.json` has no `bin` and ships `dist` only; `sdks/python/pyproject.toml` has no `[project.scripts]`; `sdks/java` has no plugin or codegen artefact. By the spec's codegen plugin and binary subcommands their stubs come from `protoc-gen-ostrel`, which is the `ostrel` binary invoked through a symlink of that name: **the generator of those three languages is the node binary, that is, the image.** The harness lets the node binary be `OSTREL_BIN`, which the repository builds, so three stages following the table of ADR 1081 would generate their stubs with repository-built code by design, and the rule that makes a repository stub unprovidable would hold for Rust only.

## Decision

Where the stub generator is the node binary (TypeScript, Python, Java), **the artefact under provenance is the binary, and it must be the released artefact**: the binary of an image, extracted from a container of the image, never a binary the repository built.

- `OSTREL_BIN` is allowed for the nodes, as everywhere, and is **refused for the stub-generation step** of those stages. A stage run with `OSTREL_BIN` and no `OSTREL_IMAGE` fails there, naming the rule, instead of generating with the binary.
- On a pull request the image is the one built from the commit by the release's own packaging (`ostrel:<version>`), which stands for the released image as the packed crates stand for the published ones; after the first tag it is `ghcr.io/naharoo/ostrel:<version>`.
- The extraction is `NodeSource::released_binary_in`, which returns the binary of an image after the entrypoint printed this release's version, and is an error for a binary source. A stage calls it and nothing else to obtain its generator, then links the result as `protoc-gen-ostrel` in a directory of the consumer's own and runs it through the tool of its language: `protoc --plugin=protoc-gen-ostrel=… --ostrel_out=lang=<ts|python|java>:<dir>`, from an npm script for TypeScript, from the consumer's build for Python, from a Gradle task for Java.
- The contract of each stage carries the run name of ADR 1081 (the `Run` enum), and the caller prints it from its generated stub; so for these languages too a stub generated from the repository's contract cannot satisfy the check, whichever binary generated it. The released-artefact rule is what makes the generator itself the release's.

Per stage, so that no stage re-derives it:

| Stage | Generator | Refused | Runs where |
|---|---|---|---|
| TypeScript | `ostrel` from the image, as `protoc-gen-ostrel`, `lang=ts` | `OSTREL_BIN`; a generator in `node_modules` that the package does not ship | where the image's binary runs (Linux, the dev container) |
| Python | the same, `lang=python` | `OSTREL_BIN`; a generator from the repository's `sdks/python` | the same |
| Java | the same, `lang=java`, from a Gradle `Exec`/protoc plugin path | `OSTREL_BIN`; a generator project or `includeBuild` | the same |

Each stage also states, in its own ADR or commit, that the SDK packages ship no generator, so that the table is not read as a missing artefact: if a package later ships one, its stage uses that and this rule stays for what remains.

## Consequences

The interaction with [ADR 1080](1080-the-consumer-exchange-is-m1-s-first-criterion-three-nodes-on-redis-with-the-responder-and-the-caller-on-different-nodes-and-the-harness-judges-it.md): the image route copies the binary out of the image, so "the released artefact" and "a binary on the host" are the same file once extracted. What separates them is the source the harness is told: an image reference (accepted: it went through the release's packaging) or a path (refused for generation). The rule therefore needs the image path to exist and does not need it to start nodes from containers; if it ever stops extracting (the gap recorded in `DEFERRED.md` is closed by running the nodes from the image), generation keeps extracting, because a protoc plugin is an executable of the host.

A host that cannot run the image's binary (darwin with a Linux image) cannot run these stages; they run in the dev container and in CI, as the whole harness does.

The check is first shown red as the others are: a stage's case file includes a run with `OSTREL_BIN` set that must be refused naming this rule, and the unit test of `released_binary_in` refuses a binary source.
