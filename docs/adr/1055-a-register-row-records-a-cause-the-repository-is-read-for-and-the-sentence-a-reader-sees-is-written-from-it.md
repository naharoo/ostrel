# 1055. A register row records a cause the repository is read for, and the sentence a reader sees is written from it

- Status: Accepted. Amends [1040](1040-the-cross-language-matrix-is-the-product-of-a-language-table-and-the-exchanges-and-every-cell-carries-a-verdict.md): a row records a cause, not a reason; and [1042](1042-a-port-s-fixtures-are-found-at-a-path-the-matrix-knows-so-a-port-that-builds-them-and-leaves-its-row-in-the-register-fails.md): the claim the matrix checks against the repository includes the cause
- Date: 2026-12-21

## Context

[ADR 1040](1040-the-cross-language-matrix-is-the-product-of-a-language-table-and-the-exchanges-and-every-cell-carries-a-verdict.md) gave the matrix a register of the languages with no fixtures yet, "one row per language and the reason it is not in the matrix", and had a cell of a registered language print that reason and end. [ADR 1042](1042-a-port-s-fixtures-are-found-at-a-path-the-matrix-knows-so-a-port-that-builds-them-and-leaves-its-row-in-the-register-fails.md) made the rows "claims about the repository, not about one machine's environment", checked on every run: a row whose fixtures exist fails the matrix, and a missing fixture with no row fails it too.

Both checks read **whether** a row should exist. Neither read **what the row said**, and the reason was free text. The register's Java row therefore said that the Java SDK "is built by a work package of its own and has not landed" for as long as it took someone to read it against the tree — through the landing of the SDK, its test kit and its conformance driver. The row was right that Java is not in the matrix and wrong about everything else, and nothing could report it: a sentence in a `&'static str` is not a claim any check can evaluate.

The obvious repair makes the defect harder to see rather than impossible. A check that refuses a reason containing "has not landed" where the SDK is there would have been red on that sentence and **green on the next stale sentence phrased differently**, which is this milestone's own finding about instruments that can only fail one way.

## Decision

A register row records a **cause**, which is a value, and the sentence a reader sees is **written from the cause** at the moment it is shown.

- The causes are `SdkUnported` — no SDK of this language, so the port writes the SDK and the fixtures together — and `FixturesUnwritten` — the SDK has landed and the two fixtures are the whole of the gap. A cause is added when a third kind of gap exists, not before.
- `Cause::why(language)` writes the sentence, and a verdict of a cell that does not run prints it. **The row and the sentence cannot drift apart**, because there is only the row: no sentence is stored.
- **The cause is a claim about the repository, and the matrix is read against it.** An SDK has landed when `sdks/<slug>` is a directory and the `justfile` defines `ready-<slug>`; a row recording `SdkUnported` for a language whose SDK is there fails, naming the tree and the recipe it found. This extends 1042's rule from whether a row belongs to what the row asserts, over the same source — the repository — and on the same occasion, every run.
- The claim is checked **structurally and not by phrasing**. Nothing reads the sentence; the test compares the recorded cause with the cause the repository shows, so no wording of a stale row can pass.

1040's description of a row — "the reason it is not in the matrix" — reads as the cause and the sentence written from it. Everything else in both decisions stands: the register is still the one place the matrix shrinks, a port still joins by deleting its row and building two executables at the canonical paths, and all three failures of 1040 are unchanged.

## Consequences

The register cannot carry a stale explanation, which is the failure it had. A reader of a verdict gets a sentence that is true of the repository at the moment it is printed, rather than true of the repository on the day someone typed it.

The cost is that each kind of gap must be nameable as a value before it can be recorded. A gap that is neither of the two causes cannot be written down at all until the enum gains a case — which is the intended trade: a new case is a line of code with a test behind it, where free text was a line nobody could check.

The pattern generalises past this register, and that is the part worth taking: **a claim stored as prose can only be checked by a check that guesses its phrasing; a claim stored as a value can be checked against the thing it describes.** Anywhere a document or a table explains a state, the explanation can be derived from the state instead.

## Alternatives considered

- **A check that reads the reason for forbidden phrases.** Rejected: red on the sentence that existed, green on the next one, and it teaches a writer to rephrase rather than to be right.
- **Deleting the reason and printing only the language.** Rejected: the verdict exists to tell a reader why a cell did nothing, and a bare language name sends them to the source.
- **Recording the cause and the sentence side by side.** Rejected for the defect it reproduces: two fields that must agree are two fields that will not, which is what this decision removes.
- **A new decision rather than an amendment of two.** Rejected as a framing: nothing in 1040 or 1042 is reversed, so this records the refinement and both of them point here, which is the house rule for changing what an accepted ADR says.
