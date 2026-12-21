# 1087. The Java builds of one event are counted and pinned and restore the Gradle home by restore keys, and the mirror that would remove the cause is not this repository's

- Status: Accepted
- Date: 2026-12-21

## Context

A cold Gradle build resolves its plugins and libraries from the Gradle Plugin Portal and Maven Central. Four cold runs died on that network, in two shapes (a TLS handshake that was terminated, and a `429 Too Many Requests` for a Kotlin Gradle-plugin BOM), every time in `:buildSrc` configuration before a line was compiled. A pull-request event starts several Gradle builds at once from one runner pool, and an Actions cache written on a branch is not readable by the first run of that branch, so the first push of a branch resolves everything several times concurrently.

The builds were counted from the workflows, and the count was already larger than the three the register row named: `ready-java`, the `java` leg of `sdk-conformance` and `example-tests-java` in `ci.yml`, and `package-maven` in `release.yml`. The `e2e` job's three shards also build the Java matrix fixtures through `just polyglot-fixtures`, which makes seven builds per event.

Both caches that were considered key the restore differently. `actions/setup-java` with `cache: gradle` keys on a hash of the build files and **sets no restore keys, on purpose** (its source says it starts "with a clear cache after dependency update"), so the run that changes a version starts cold. `gradle/actions/setup-gradle` with the default provider keys on the job and the commit and falls back, by key prefix, to the most recent entry of the same job and matrix, then of the same job, then of the same runner, on the branch first and the default branch after it. Its `basic` provider is the `setup-java` strategy again, without restore keys.

## Decision

**The honest fix is a mirror or a repository proxy of Maven Central and the Plugin Portal, and it is not a change to this repository.** It needs a repository manager the project owns or rents (a proxy repository with credentials the runners can read, or the same behind an organisation-wide runner setting), the three repository declarations of `sdks/java` pointed at it, and a decision about who operates it. None of that can be done inside the repository, and without it no change here removes the cause. This is not a deferral and no register row remains: there is no further work in the repository that would close the row.

**The fan-out is not reduced by ordering.** `needs:` cannot order jobs of different workflows, so `package-maven` stays concurrent whatever `ci.yml` does, and ordering the `ci.yml` jobs puts the two minutes of `ready-java` on the critical path of every run to remove one resolver of seven. That costs every run more than it saves the few that would have failed.

**The first resolution stops being cold.** Every Gradle job of a pull-request event sets up Gradle with `gradle/actions/setup-gradle` directly after its JDK and does not also cache with `setup-java`. Its default provider restores by the restore-key chain above, so a run that changes a version restores the previous Gradle home and resolves only what changed, and the first push of a branch restores the default branch's. Only a run of the default branch writes the cache. `release.yml` pins the action by commit, as every action of that workflow is.

**The count is held by a test.** `xtask/tests/gradle_fan_out.rs` derives the builds one pull-request event starts from `ci.yml` and `release.yml` together (a job that sets up a JDK and is not held to another event, times the cells of its matrix) and compares them with a pinned list. A job added to either workflow, or a matrix that grows, fails the test and names the job; a job that stops running Gradle fails it too, so the pin only falls with the workflows. The same file fails a Gradle job without `setup-gradle`, with `cache` on `setup-java`, with a command between the JDK and the cache restore, or with a provider or option that gives up the restore keys.

## Consequences

A restored Gradle home resolves little or nothing from the network, so the failures this decision targets become rarer, and not impossible: a run that misses every key, an evicted cache or a changed Gradle wrapper still resolves cold, and the mirror remains the only fix for that.

The restore-key behaviour of the default provider is documented, not observed: its caching library is a proprietary component the action downloads, and no run of it is part of this change. What was read in source is that `setup-java` and the `basic` provider set no restore keys. The first runs on the default branch will show whether the entry written by one job is restored by the others; the job summary of `setup-gradle` reports each entry read and written.

The default provider is free for public repositories and a free preview for private ones. A repository that turned private, or a change of those terms, would send the jobs back to `cache-provider: basic` and to a cold run on the version change, which the test rejects and would have to be changed with an ADR.

`package-maven` reads a cache and builds an artefact the release publishes. That risk was already named for `setup-java`'s cache in `release.yml`; it is the same one.

## Alternatives considered

- **Ordering `package-maven` and the `ci.yml` jobs.** Not possible across workflows, and two minutes on every run for the part that is possible.
- **Gradle's repository retry.** An internal, undocumented system property; a gate must not rest on it.
- **A cache keyed on a lockfile.** The build has none, and a key on `libs.versions.toml` is cold on the run that changes a version.
- **`actions/cache` on the Gradle home with restore keys, by hand.** It restores everything the last run left and never drops what a later run stopped using, so the entry only grows; `setup-gradle` removes what a successful job did not use before it saves.
