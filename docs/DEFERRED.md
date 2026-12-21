# Deferred work

What is left out of a milestone on purpose, and what a later milestone or a later change has to pick up. It lives here, outside `docs/milestones/`, because that directory is deleted when the roadmap is done and these items outlive it.

**A change that defers something adds a row in the same change**, the way a change that adds a term updates the glossary. A row says what is missing, why it waits, who should take it, and what waiting costs. The change that does the work deletes the row.

M8 closed every row it inherited: each was built, or closed by an ADR that records the stance the repository keeps from then on (a decision is reopened by a new ADR, not by a row). A new row goes in a table under a heading that says what kind of work it is, and needs an owner before the milestone it belongs to is decomposed.

## Proving a published package, not only an installed one

After a tag, `check-published.sh` installs each package from its registry and loads it, and `check-released.sh` builds a consumer of each language from the files the registries serve and has it **call** through the released image, and runs each test kit's example tests against that image ([ADR 1098](adr/1098-the-post-tag-checks-fetch-what-each-registry-serves-into-the-directories-the-harness-takes-and-pull-the-image-first-so-that-an-answer-from-a-registry-is-what-a-green-says.md)). One thing is still loaded and never called.

| What is missing | Why it waits | Who takes it | What waiting costs |
|---|---|---|---|
| **The published test kits are run, not only loaded.** The example tests run the kit of the tagged **source** (`sdks/python`, `sdks/ts`, `sdks/java`) against the released image; `ostrel-testkit` from PyPI, `@naharoo/ostrel-testkit` from npm and `ostrel-testkit` from Maven Central are installed by `check-published.sh` and imported or resolved, and no test starts a node through them. The consumers install the SDKs, never the kits. | A consumer that depends on a kit and starts a node through it is a second harness: it needs the kit's own node source (`OSTREL_IMAGE`) and a stub contract of its own, which the example tests already have beside the source of each kit. | Unscheduled. | A kit package that is broken as published and sound as source (a file missing from the tarball, a wheel without `ostrel/testkit`) is seen by the contents check before it is sent and by the load after it is published; a defect that only a started node shows would be found by the first user. |

## The released image as a node

The three test kits start the released image through its entrypoint as a `dev` node after every tag, and [ADR 1099](1099-the-released-image-is-proven-as-a-dev-node-by-the-example-tests-of-the-three-kits-and-the-row-that-asked-for-the-consumer-harness-to-start-its-nodes-from-it-is-narrowed-to-the-serve-command-of-the-released-image-which-no-check-runs.md) records what that proves and what it does not.

| What is missing | Why it waits | Who takes it | What waiting costs |
|---|---|---|---|
| **`ostrel serve` on the image the registry serves.** The kits replace the image's command (`serve`) with `dev ...`, so the default command, a mounted configuration and Redis reached from inside a container are run on the image of the release only before the tag (`scripts/image-test.sh` in the `image-test` job, and the kind acceptance, both on an image built from the same binaries), never on the image pulled after it. | It is a job in the release workflow and a mode of `check-released.sh` that pulls the image and runs `scripts/image-test.sh <image> <version>`, which already takes an image; the release workflow was outside the work package that found the gap. | The next change to the release pipeline. | A defect in what the registry serves and not in what was built (a manifest that names a different digest, the `linux/amd64` variant, which has been run only as the image of a commit) is found by the first user running `serve`. |
| **A consumer on a host that is not Linux.** The consumer harness executes the Linux `ostrel` binary it copies out of the image, so `just consume-*` cannot run on a host whose operating system or architecture is not the image's; developers run it in the dev image. | Starting the consumer's nodes as containers on a network shared with Redis is the only way, two days in the shared harness, and CI is Linux. | Unscheduled. | A developer on another host runs the consumers in a container, as the dev image does. |

## The Java build resolves Maven Central with no mirror

The Java build is not hermetic: `gradlePluginPortal()` and `mavenCentral()` are resolved on every cold run, and five cold runs have now died on the network in two shapes (`Remote host terminated the handshake`, and `Received status code 429` for `kotlin-gradle-plugins-bom`), each of them in `:buildSrc` configuration before a line was compiled. [ADR 1087](adr/1087-the-java-builds-of-one-event-are-counted-and-pinned-and-restore-the-gradle-home-by-restore-keys-and-the-mirror-that-would-remove-the-cause-is-not-this-repositorys.md) reduces what the repository can: the Gradle builds of one pull-request event are six, counted by `xtask` and pinned, and every Gradle job restores the Gradle home by `setup-gradle`'s restore keys. What it cannot do is remove the cold resolution.

| What is missing | Why it waits | Who takes it | What waiting costs |
|---|---|---|---|
| **A mirror or a repository proxy of Maven Central and the Gradle Plugin Portal**, with the repository declarations of `sdks/java` pointed at it. Until one exists a cold resolution reaches Maven Central: a cache that misses every key, an evicted entry, a changed wrapper, and every tag build, since `maven-validate`, which builds the artefact the release publishes, sets up no cache. | It needs a repository manager the project owns or rents and a decision about who operates it; nothing inside the repository provides one. The restore of the Gradle home narrows how often a run resolves cold on the strength of the action's documentation, and no run of it has been seen. | The maintainer, outside the repository; the declarations then change in a package of their own. | A Java job that fails on the network and not on the build, on a run that restores nothing: the first push of a branch, a tag. It costs a re-run, and the risk is habituation, a network red that stops being read. **The row is deleted when a real run on the default branch shows, in the job summary of `setup-gradle`, an entry written by one job restored by another and by a pull request that changed a version of the build.** |

## The deprecation warning is not observed in the conformance vocabulary

| What is missing | Why it waits | Who takes it | What waiting costs |
|---|---|---|---|
| **An observation of the deprecation warning in the conformance vocabulary**, so that a `Welcome.sdk_status` that is `DEPRECATED` is seen to warn, and a status the SDK cannot name is seen not to. Today the warning is a line in each SDK's own log, which no driver reports. | The reading of an unknown status (no warning) is decided in [ADR 1077](adr/1077-an-sdk-status-a-register-refusal-reason-and-a-stream-end-code-the-sdk-cannot-name-never-change-what-the-responder-does.md) and is asserted only in part: that the session registers and serves. A log capture in four drivers is a day for a warning that changes no delivery, safety or security guarantee. | An SDK change that touches the SDK logs. | A port that read an unknown `sdk_status` as `DEPRECATED` would warn about a state nobody said, and no scenario would fail. |
