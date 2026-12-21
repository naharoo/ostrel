# 1043. The support window is proven by moving the release a node serves, and a participant's stamp is the version its build announces

- Status: Accepted
- Date: 2026-12-20

## Context

[ADR 0902](0902-sdk-unsupported-and-the-support-window-are-proven-from-an-embedded-node-that-drives-foreign-fixture-processes-and-cross-release-interop-waits-for-real-releases.md) proves the support window from an embedded node serving a release a program names, driving fixture processes "each fixture built with its SDK stamped at a version the test names". [ADR 1040](1040-the-cross-language-matrix-is-the-product-of-a-language-table-and-the-exchanges-and-every-cell-carries-a-verdict.md) left the mechanism of a stamped build to the stage that builds one, and said that for Rust a stamp is a build of the crate at another version and not a flag.

There is no such build. `SDK_VERSION` is `env!("CARGO_PKG_VERSION")` of `ostrel-sdk`, and the version of a package is not something a build can override: a stamped Rust fixture would mean a second copy of the crate's source with a rewritten manifest, built inside a test. The flag that would make it cheap is the one ADR 1040 ruled out, and for a good reason: a build that can announce a version it was not built at is a back door in a released SDK, and an SDK that lies about its version makes every window a node enforces meaningless.

What the window judges is not a build, though. `SupportWindow::support` reads the version an RPC announces and the release the node serves, and nothing else — not the SDK's name, not how it was built.

## Decision

**The window is a relation between two versions, and the free variable is the release the node serves.** Every verdict of the window is reachable by moving the node's release around a stamp that never moves: the `Embedding::serving_release` seam of [ADR 0745](0745-an-embedded-node-judges-sdks-against-a-release-a-program-names.md) is the whole mechanism, and no SDK gains a way to announce a version it was not built at.

**A participant's stamp is the version its build announces**, which is a fact of the participant and not an argument of the harness. Every SDK of the matrix is published at the version of the workspace, so a participant of any language announces the version of the build under test; the harness takes the stamp from `SDK_VERSION` and derives each case from it, and a participant that announced something else fails its cell by the outcome the case expects. The axis of the window scenarios is (language, case), where a case is how a release treats the stamp.

**The four cases are derived from the stamp and from the configured window, never written as versions.** With the stamp `s` and `sdk.supported_minor_window` of the configuration:

| Case | The release the node serves | What the window says |
|---|---|---|
| `Inside` | `s` | `Supported` |
| `Deprecated` | minor `s.minor + window + 1` | `Deprecated` |
| `BelowTheWindow` | minor `s.minor + window + band + 1` | `Unsupported` |
| `OfAnEarlierLine` | major `s.major + 1` | `Unsupported` |

`band` is the two minors a release serves below its window, which `ostrel-core` keeps as a constant of its own; the matrix states the same number once and a unit test proves each derived release gives the verdict its case names, by asking the real `SupportWindow`. A change to either number fails those tests instead of moving a case quietly into another verdict.

**What a case shows is a transcript and a refusal, as in [ADR 1041](1041-a-port-joins-the-matrix-with-two-executable-fixtures-that-speak-one-scripted-contract-on-their-command-line-and-standard-output.md).** A case the window serves is the ordinary cell of the matrix: both fixtures run and the caller prints the script of its exchange. A case the window refuses is a fixture that fails, and the contract of a fixture gains one rule in each direction: a caller whose call the node refused prints `failed: <the message the node gave>` as its last line and exits non-zero, and a responder the node refused says `not ready: <the message the node gave>`. The message is the node's own, not the SDK's wrapper around it, so the four languages print the same line.

A node refuses the two roles in two different ways, and a fixture reads both: a Session is refused at its rpc, with `FAILED_PRECONDITION` and the message, and a call is refused by its *outcome*, `REJECTED` with the reject reason `SDK_UNSUPPORTED` and the message as its detail. For Rust that is `ServeError::Refused` on one side and the detail of the `Failure` of a `CallError::Ostrel` on the other; a transport status of a call (`StreamBroken::Rpc`) is read the same way, for the refusals a node does make at the rpc.

**`DEPRECATED` is read at the wire, from the `Welcome` a Session gets**, by a test of its own per case that needs no fixture of any language: the node's judgement of a version is the same for every SDK name at that version, which is a property of `SupportWindow::support` that a unit test pins. The Rust SDK surfaces the deprecation to the program as a log, which is what [§30.9](../spec/30-sdks-codegen.md) asks of an SDK, and its own unit tests cover that; each port covers it in its own tests when it lands.

## Consequences

The window is proven end to end, in every verdict, with the SDK as it is built and published, and the proof needs no second build of anything. A port joins the window scenarios exactly as it joins the matrix: two fixtures and a deleted row, plus the two refusal lines above.

What this does not prove stays what ADR 0902 said it was: an SDK built from the source of release N−4 speaking to a node of release N. Only real releases show that, and the post-release job of ADR 0902 is where it is shown. A port that can be built stamped at another version gains nothing here and loses nothing: the cases are the same.

## Alternatives considered

- **A flag or an environment variable that makes an SDK announce another version.** Rejected by ADR 1040 and again here: it is a back door that ships, and the thing it would test is the thing it would break.
- **Building `ostrel-sdk` from a copy of its source with a rewritten manifest.** It is a cargo build inside a test, minutes of it, for a fixture whose only difference from the real one is three digits the node reads out of a string.
- **Bumping the workspace version so that older minors exist.** ADR 0902 rejected it: it moves the product to make a test possible.
