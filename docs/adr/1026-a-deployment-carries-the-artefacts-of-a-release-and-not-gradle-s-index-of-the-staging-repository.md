# 1026. A deployment carries the artefacts of a release and not Gradle's index of the staging repository

- Status: Accepted. Amends [1021](1021-a-publication-is-built-and-its-contents-are-checked-against-the-release-before-it-is-sent-and-the-checks-reach-no-registry.md)
- Date: 2026-12-20

## Context

`build-maven.sh` publishes to a file repository, and Gradle writes a `maven-metadata.xml` per artefact there, with its four checksums — its index of that repository. `central_bundle.py` bundled **every** file under the group, so the deployment uploaded to the Central Portal carried two files that nothing signs, among ten that are signed.

Nobody saw it, because the dry run's signature check verified every signature it found and counted them: the two unsigned files were simply not found, and the run printed a reassuring line. The check now compares the count with the files that must be signed, and the first run after that said **10 of 12**.

Maven Central requires a `.asc` for every file of a deployment. So either the two files are signed, or they are not deployed.

## Decision

They are not deployed. `central_bundle.py` leaves out `maven-metadata.xml` and its checksums, and is the **one definition of what a deployment holds**: `--list` prints it, and `package-maven.sh` counts the files that must be signed from that list rather than from the directory, so the deployment and the check cannot drift. The real dry run now reads `10 of 10`, every file of the deployment signed.

The files stay in the staging repository. `install-maven.sh` resolves the test kit from those staged files, and the kept `maven-release` artefact is the staging repository; only the bundle changes.

The decision is about what the file **is**, not about what Central does with it:

- It is an artefact of *how a release is staged*, not something a consumer resolving from Central needs. Central keeps its own metadata for the coordinates it serves.
- Sonatype's own `central-publishing-maven-plugin` deletes its metadata before bundling (`Pre Bundling - deleted …/maven-metadata-central-staging.xml`), and its 0.12.0 release notes record deployments **rejected** — `Bundle has content that does NOT have a .pom file` — because Maven 3.10.0 left stray files in the staging repository that were not removed before bundling. Our two files sat in exactly that place: beside a version directory, with no POM next to them.
- The Portal's own documentation of a bundle shows a tree of version directories and no metadata, and an independent publishing action excludes `maven-metadata.xml*` for the same reason.

## Consequences

**What is still not known.** Whether the Portal would have accepted the unsigned file, ignored it or rejected the deployment is read-not-run: no one can answer it before a tag, and this change is not evidence about it. What the evidence above establishes is that the file is not part of a deployment and that two independent implementations remove it; the choice was made on that, and the failure it avoids is the one that would have been hardest to explain.

Either way the cost was bounded: `maven-validate` uploads for validation before anything irreversible, so a rejection would have failed the first tag with nothing published ([ADR 1021](1021-a-publication-is-built-and-its-contents-are-checked-against-the-release-before-it-is-sent-and-the-checks-reach-no-registry.md) and the order it records). This is a choice between two failures that are both caught, and the better one to have.

A stray file that appears in the staging repository in future is now caught rather than shipped: anything the bundle carries must have a verified signature, and the count says so by name.
