# 1025. The spec's description of how M9's last two clauses are proven is corrected to what the repository does

- Status: Accepted
- Date: 2026-12-20

## Context

[§31](../spec/31-milestones.md)'s M9 acceptance said that every pull request proves clauses (5) and (6) "by building the image of the commit, by dry runs of each publication and by installing each artefact **from a local registry**". No code in the repository installs an artefact from a local registry: `cargo package` builds and compiles the packaged source, and the three crates are first installed from crates.io by the post-publish job of the first tag. [ADR 0904](0904-the-publication-of-each-sdk-is-proven-by-dry-runs-and-a-local-registry-on-every-pull-request-and-the-real-registries-by-the-first-tag.md) made the same claim, together with a consumer that runs M1's first criterion and a post-publish job that runs it against the published image; all three were struck there and the two that are real work were written up in [`DEFERRED.md`](../DEFERRED.md).

That left the normative document asserting a verification method nobody performs — the worst copy of the claim, because a reader takes a spec sentence for coverage and stops looking.

## Decision

The sentence names what the branch does: "by building the image of the commit, by dry runs of each publication and by **installing each artefact into a clean consumer that loads it**".

**Clause (6) itself is unchanged.** It still asks that all four packages install from their registries at one version and run M1's first acceptance criterion, and the criterion half is deferred rather than quietly dropped: [`docs/milestones/M9.md`](https://github.com/naharoo/ostrel/blob/74220eb99/docs/milestones/M9.md)'s acceptance table says what is proven and what is not, and `DEFERRED.md` carries the two rows with their owners and sizes.

The replacement is exact about what each consumer does, which is more than the struck sentence claimed in one respect and less in another: the npm tarballs are imported, the wheel is imported in a fresh virtual environment, the Maven artefacts are resolved by a Gradle project that must find both Ostrel jars on its runtime classpath, and `npm publish --dry-run` reports what publishing each tarball would do; no consumer calls an operation, and no crate is installed from an index.

### The authority this was taken under

`AGENTS.md` rule 6 reserves the spec's product decisions for the maintainer. This is not one: the clause is untouched and only the description of how it is verified changes, from a method that does not exist to the one that does. It was taken under the standing authorization to decide on the maintainer's behalf and record it, and it is recorded here so that it can be reversed in one read.

**Before** (`docs/spec/31-milestones.md`, M9 acceptance): "…by dry runs of each publication and by installing each artefact from a local registry, and the first tag proves the rest".

**After**: "…by dry runs of each publication and by installing each artefact into a clean consumer that loads it, and the first tag proves the rest".

## Consequences

The spec, ADR 0904, ADR 1021 and [`docs/milestones/M9.md`](https://github.com/naharoo/ostrel/blob/74220eb99/docs/milestones/M9.md) now say the same true thing, and the gap between the clause and what proves it is a deferral with an owner rather than a sentence that reads like coverage. Building the local crates registry, or the consumer that makes a call, deletes the matching `DEFERRED.md` row and lets this sentence grow back.
