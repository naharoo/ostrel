# 1088. The Java matrix fixtures are built once per event by one job and handed to the e2e shards as an archive, whose launchers find their jars beside themselves

- Status: Accepted
- Date: 2026-12-21

## Context

[ADR 1087](1087-the-java-builds-of-one-event-are-counted-and-pinned-and-restore-the-gradle-home-by-restore-keys-and-the-mirror-that-would-remove-the-cause-is-not-this-repositorys.md) counts the Gradle builds one pull-request event starts. Three of the seven it found were the three `e2e` shards, each building the Java matrix fixtures through `just polyglot-fixtures`: a fan-out this milestone added, from four builds to seven, by landing the Java fixtures. Each shard resolved the same artefacts from the same repositories at once, as the jobs of the Java gates do.

The lever inside one workflow is a job the shards depend on. What it hands over has to survive the hand-over, and the Java launchers did not: they were shell files that named the JDK that built them by absolute path and the jars of the classpath by absolute path, most of them in the Gradle cache of the machine that built them. A shard could not have run them, and a second container of the same worktree could not either (the first run of this change found the jars of an earlier container gone).

## Decision

**One job, `java-fixtures`, builds the Java fixtures and the three `e2e` shards `need` it.** The job sets up the JDK and Gradle, runs `just polyglot-fixtures-java`, packs the result with `just java-fixtures-pack` and uploads it as an artefact. Each shard downloads it and runs `just java-fixtures-unpack`. The shards set up a JDK, as the fixtures run on one, and no Gradle; the Python and TypeScript fixtures, which resolve nothing from a registry that a shared build would save, are built in each shard by their own recipes. `just polyglot-fixtures` is the three recipes in one, for a machine that builds them all.

**The launchers are made to be carried.** `matrixFixtures` copies the jar of the fixtures and every jar it runs on into `fixtures/build/matrix-lib`, and each launcher puts that directory, found beside the launcher, on the classpath and runs `java` from `JAVA_HOME` where it is set and from the path where it is not, as `gradlew` chooses its JDK. The archive is a tarball of `caller`, `responder` and `build/matrix-lib`, because the artefact action keeps no file mode and a launcher that lost its executable bit would fail every cell.

## Consequences

The Gradle builds of one event fall from seven to five on the tree this was measured on, and the pin says so; the merge of the Java consumer job (`ci/consumers-java`) makes the pinned total six, and the three shards' reduction is unchanged. No shard resolves from Maven Central any longer.

A launcher no longer runs the JDK that built it: a machine whose `JAVA_HOME` or path names another JDK than the one Gradle ran on runs the fixtures on that one, and a JDK older than the build's fails loudly on the class version. On CI both jobs set up the same JDK by the same action and `JAVA_HOME` names it; a runner image that rolled out between the two jobs would change the patch version and nothing else, which the class files allow.

What no run here has seen is the hand-over on CI itself: the upload, the download and the unpack are unrun. What was run is the same hand-over between two containers that share nothing but the worktree: one built and packed, a second with no Gradle home unpacked and played every cell of the matrix with a Java side and the Java window and signal cells (12 tests, all passed), and a launcher copied to another directory ran from there.

The fixtures are one job more per event. The shards already wait for `ready`, and wait longer only where `java-fixtures` outlasts it.

## Alternatives considered

- **Sharing the fixtures of all three languages.** The Python launchers embed the interpreter of a virtual environment and the TypeScript ones the installed dependencies, both of which are resolved from registries a shard reaches without Gradle; an archive of them would carry absolute paths of a toolchain cache that two jobs do not promise to share.
- **Keeping the absolute launchers and archiving the Gradle cache they point into.** It carries hundreds of megabytes to save a build, and it fails the first time the two jobs' runner images differ.
- **Holding the Java cells in one shard.** The shards are a partition of the test names by count, which does not follow a language.
- **Uploading the files and restoring the mode in the shard.** One more step per shard that can be forgotten, for a tarball that is already one file.
