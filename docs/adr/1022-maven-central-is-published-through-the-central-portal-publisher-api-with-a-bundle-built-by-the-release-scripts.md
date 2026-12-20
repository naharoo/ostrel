# 1022. Maven Central is published through the Central Portal publisher API with a bundle built by the release scripts

- Status: Accepted. Amended by [1021](1021-a-publication-is-built-and-its-contents-are-checked-against-the-release-before-it-is-sent-and-the-checks-reach-no-registry.md)
- Date: 2026-12-19

## Context

The Central Portal accepts a bundle of signed artefacts. The group is `io.github.naharoo` (verified through the maintainer's GitHub account).

## Decision

The release builds a bundle (`central_bundle.py`: the artefacts, `.asc` signatures, `.md5` and `.sha1` checksums) and works in two steps a long way apart, because a Maven Central version can never be deleted. `maven-validate` uploads it with `POST /api/v1/publisher/upload?publishingType=USER_MANAGED`, which validates without publishing, and polls `status` until `VALIDATED` (a `FAILED` stops it), passing the deployment id on. `maven-central`, the last job of the release, checks that the deployment is still `VALIDATED`, publishes it with `POST /api/v1/publisher/deployment/<id>` and polls until `PUBLISHED`. A deployment already `PUBLISHED` is not published again. The token reaches curl through a configuration file removed afterwards and is never printed. A version the portal already holds is checked by state before upload, and a pair with one artefact published and not the other is refused, since a deployment is atomic. The order and the reasons are in [1021](1021-a-publication-is-built-and-its-contents-are-checked-against-the-release-before-it-is-sent-and-the-checks-reach-no-registry.md).

## Consequences

A Gradle publishing plugin of a third party is avoided; the format is checked by `artefacts.py` before upload.
