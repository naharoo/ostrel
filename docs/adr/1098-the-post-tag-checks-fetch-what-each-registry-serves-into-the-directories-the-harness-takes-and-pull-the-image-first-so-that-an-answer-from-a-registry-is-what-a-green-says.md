# 1098. The post-tag checks fetch what each registry serves into the directories the harness takes, and pull the image first, so that an answer from a registry is what a green says

- Status: Accepted
- Date: 2026-12-21

## Context

M9's acceptance clauses 5 and 6 were each proven in part. Clause 5, each test kit's example tests against the released image, had no job after a tag; clause 6, four packages installed from their registries running M1's first criterion, had a consumer that loaded each package and none that called. [ADR 1082](1082-the-source-of-a-consumer-s-artefacts-is-one-input-a-directory-of-the-packed-files-so-that-pointing-the-harness-at-a-registry-changes-that-input-and-nothing-else.md) made the artefact source of a consumer one input, a directory.

Two ways to resolve from a real registry are cheap to write and cannot fail as a registry would. A package manager answers a fixed version from its cache before it asks (measured: Gradle resolved a version from a server of its own, the server was stopped, and the same build, not offline, resolved it again and exited 0), and the harness itself uses an image of the right name that is already local (measured: `consume-rust.sh` passed with `OSTREL_IMAGE=ghcr.io/naharoo/ostrel:9.9.9`, a name no registry holds, once the released image had been tagged with it locally, and failed with `manifest unknown` once it had not). A green from either says that something answered, not that a registry did.

## Decision

1. **`scripts/release/fetch_published.py`** downloads the files of one version from crates.io (its sparse index and download), npm, PyPI and Maven Central into `crates/`, `npm/`, `python/` and `maven/` of one directory, which are the inputs the four consumers already take. It is no resolver: one request per file, no cache, no retry, no fallback, each file compared with the digest the registry publishes beside it (the index checksum, the `integrity` of the packument, the digest of PyPI's JSON, the `.sha1` of Maven Central), a yanked crate or a PyPI release without a wheel and an sdist refused, and every failure names the registry, the address and what it said. The harness does not change.
2. **`scripts/release/check-released.sh`** has two modes. `examples <python|ts|java>` and `consumers` both begin by `docker pull` of `ghcr.io/naharoo/ostrel:<version>`, so that the registry answers for the reference whatever is local, and refuse an image whose revision label is not the commit of the tag. `consumers` then fetches, and runs the four consumers on the fetched directories with `OSTREL_IMAGE` the released image; `OSTREL_BIN` is unset.
3. **`release.yml`**: `published` also runs `check-released.sh consumers`; `released-examples-python`, `-ts` and `-java` run `check-released.sh examples <language>` after `release`. All have the tag condition and no `continue-on-error`.
4. The Maven step of `check-published.sh` resolves in a Gradle home that is new on every try: Gradle caches a missing module as well as a present one.
5. **A consumer job restores no cache of the dependencies it is judged on, which is ADR 1082's one input applied to a cache.** `setup-gradle` saves and restores `caches` (with `modules-2`, the downloaded dependencies) of `$GRADLE_USER_HOME`, by default `~/.gradle`. A build job wants that. A consumer job must not have a cached copy of a version answer for the registry: measured in the dev container, with `0.1.0` resolved once into the default home and Maven Central made unreachable, the resolution of `0.1.0` passed (exit 0); in a new home seeded with only the wrapper's distribution, the same unreachable registry failed with `Could not resolve io.github.naharoo:ostrel-testkit:0.1.0` (exit 1), and a version never published failed against the primed home too. `consume-java.sh` gives Gradle a home of its own (`GRADLE_USER_HOME=$work/gradle-home`, new each run, checked by `provenance.py java-gradle-home`), and a run with the default home primed resolved 156 files into that home and left the default one at its 218. So `ci/consumers-java` has no `setup-gradle` step, and `xtask/tests/gradle_fan_out.rs` names it in `CONSUMER_JOBS`, exempt from the restore-keys rule of the build jobs (and still counted as a build); a build job of the same shape is still reported. `cache-disabled: true` was the other way and the rule forbids it for build jobs, which is the right rule for them.

## Consequences

The same consumer and the same contract run against staged files on every pull request and against the registries after a tag; a difference between them is a difference in what the registries hold. What only a tag can run is the jobs themselves (the runner, the permissions, the order after `release`); everything they run is a script that was run here against the real registries and the released image.

The fetch trusts the registry's own digest, which proves that the bytes arrived as published and not that what was published is what the release built; the consumers' provenance check compares what was loaded with the fetched files.

## Alternatives considered

- **Teach each consumer a registry source.** A second harness, which ADR 1082 refuses; and the resolvers are the very thing that falls back.
- **Resolve with the package managers and read back what resolved.** Each fails differently when a registry says no (npm `ETARGET`, pip `No matching distribution`, cargo `could not be found in registry index`, Gradle `Could not find`), and Gradle alone answers from a cache when the registry cannot be reached; the read-back would be the only guard. Fetching makes the registry's refusal the first thing that happens.
