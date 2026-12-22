# 1087. The Java builds of one event are counted and pinned and restore the Gradle home by restore keys, and the mirror that would remove the cause is not this repository's

- Status: Accepted
- Date: 2026-12-21

## Context

A cold Gradle build resolves its plugins and libraries from the Gradle Plugin Portal and Maven Central. Four cold runs died on that network, in two shapes (a TLS handshake that was terminated, and a `429 Too Many Requests` for a Kotlin Gradle-plugin BOM), every time in `:buildSrc` configuration before a line was compiled. A fifth, a handshake again, met the first build of this change's own verification. A pull-request event starts several Gradle builds at once from one runner pool, and an Actions cache written on a branch is not readable by the first run of that branch, so the first push of a branch resolves everything several times concurrently.

The builds were counted from the workflows. Three were there before this milestone: `ready-java` and the `java` leg of `sdk-conformance` in `ci.yml`, and `package-maven` in `release.yml`. **The milestone itself added four more**: `example-tests-java` in `ci.yml`, and the matrix fixtures of the Java SDK, which landed with a build in each of the three `e2e` shards, which made seven. The first count of this decision found them and called the number "already larger"; it was larger because this milestone made it so.

Both caches that were considered key the restore differently. `actions/setup-java` with `cache: gradle` keys on a hash of the build files and **sets no restore keys, on purpose** (its source says it starts "with a clear cache after dependency update"), so the run that changes a version starts cold. `gradle/actions/setup-gradle` with the default provider is documented to key on the job and the commit and to fall back, by key prefix, to the most recent entry of the same job and matrix, then of the same job, then of the same runner, on the branch first and the default branch after it, and to write only on the default branch. Its `basic` provider is documented to be the `setup-java` strategy again, without restore keys.

## Decision

**The honest fix is a mirror or a repository proxy of Maven Central and the Plugin Portal, and it is not a change to this repository.** It needs a repository manager the project owns or rents, the repository declarations of `sdks/java` pointed at it, and a decision about who operates it. It is **a row of `DEFERRED.md`, taken by the maintainer outside the repository**, because the cause (a cold resolution with no mirror) and its cost (a re-run and a network red that people learn to skip) remain whatever this decision does; the row says so and says when it goes.

**The fan-out is reduced where the repository can.** The three `e2e` shards built the same fixtures; [ADR 1088](1088-the-java-matrix-fixtures-are-built-once-per-event-by-one-job-and-handed-to-the-e2e-shards-as-an-archive-whose-launchers-find-their-jars-beside-themselves.md) builds them once and hands them over, which takes the count from seven to five on the tree this was measured on (six once `ci/consumers-java` is merged in). The rest is not reduced by ordering: `needs:` cannot order jobs of different workflows, so `package-maven` stays concurrent whatever `ci.yml` does, and ordering the `ci.yml` jobs puts the two minutes of `ready-java` on the critical path of every run to remove one resolver of the pinned builds.

**The first resolution is meant to stop being cold, by the action's documentation.** Every Gradle job of a pull-request event sets up Gradle with `gradle/actions/setup-gradle` directly after its JDK and does not also cache with `setup-java`. By the documentation of the pinned action, its default provider restores by the restore-key chain above, so that a run that changes a version restores the previous Gradle home and resolves only what changed, and the first push of a branch restores the default branch's. **No run of it has been seen**: this is what the documentation of the pinned commit says, and the decision rests on it until a run shows it.

**Pinning the action's commit does not pin what runs.** `release.yml` pins `setup-gradle` by commit, as it does every action, and the action's default provider downloads its proprietary caching library when it runs, so the code that runs in `package-maven` is not the code the commit names. It is a weak point and not a hole: `package-maven` holds no secret and its output is a dry run, not what the release publishes.

**The count is held by a test.** `xtask/tests/gradle_fan_out.rs` derives the builds one pull-request event starts from every workflow file and compares them with a pinned list. A job counts when a step of it runs Gradle: `gradlew` itself, or a `just` recipe (with the arguments it is given) or a shell script that reaches it, and not when it sets up a JDK, because the runners ship one: a job that ran Gradle three times per event with no JDK step is the reason. Each cell of the job's matrix, after `include` and `exclude`, is a build unless the step is held to some cells by a condition on the matrix. A job added, a matrix that grows or a job that stops running Gradle fails the test and names the job. A matrix or a condition it cannot read, a reusable workflow and a local action fail it too, and the module names what else it does not read (Gradle reached through a language other than shell, and the `-test.sh` scripts that stand it in). The same file fails a Gradle job that does not set up its JDK, has no `setup-gradle`, caches with `setup-java` as well, runs a command between the JDK and the cache restore, sets the two up under different conditions, or gives up the restore keys by a provider or option.

## Consequences

If the documented restore behaviour holds, a restored Gradle home resolves little or nothing from the network, so the failures this decision targets become rarer, and not impossible: a run that misses every key, an evicted cache, a changed Gradle wrapper and every tag build still resolve cold, and the mirror remains the only fix for that.

The restore-key behaviour of the default provider is documented, not observed: its caching library is a proprietary component the action downloads, and no run of it is part of this change. What was read in source is that `setup-java` and the `basic` provider set no restore keys. The first runs on the default branch will show whether the entry written by one job is restored by the others and by a pull request that changes a version; the job summary of `setup-gradle` reports each entry read and written. The row of `DEFERRED.md` is deleted when they do.

The default provider is free for public repositories and a free preview for private ones. A repository that turned private, or a change of those terms, would send the jobs back to `cache-provider: basic` and to a cold run on the version change, which the test rejects and would have to be changed with an ADR.

`package-maven` reads a cache and builds the dry run of the release. The artefact the release publishes is built by `maven-validate`, which sets up no Gradle cache and is cold on every tag.

## Alternatives considered

- **Ordering `package-maven` and the `ci.yml` jobs.** Not possible across workflows, and two minutes on every run for the part that is possible.
- **Gradle's repository retry.** An internal, undocumented system property; a gate must not rest on it.
- **A cache keyed on a lockfile.** The build has none, and a key on `libs.versions.toml` is cold on the run that changes a version.
- **`actions/cache` on the Gradle home with restore keys, by hand.** It restores everything the last run left and never drops what a later run stopped using, so the entry only grows; `setup-gradle` removes what a successful job did not use before it saves.
- **Deleting the register row.** It was done in the first version of this change and undone: the cause and its cost remain, and the cache half of the row rests on documentation nobody has seen run.
- **Counting the Gradle jobs by their JDK setup.** The first version of the test did, and missed a job that runs Gradle on the runner's own JDK.
