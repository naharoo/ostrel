# 1022. Maven Central is published through the Central Portal publisher API with a bundle built by the release scripts

- Status: Accepted
- Date: 2026-12-19

## Context

The Central Portal accepts a bundle of signed artefacts. The group is `io.github.naharoo` (verified through the maintainer's GitHub account).

## Decision

The release builds a bundle (`central_bundle.py`: the artefacts, `.asc` signatures, `.md5` and `.sha1` checksums) and uploads it with `POST /api/v1/publisher/upload` using the user token, then polls `status` until `PUBLISHED` or `FAILED`. The token reaches curl through a configuration file removed afterwards and is never printed. A version the portal already holds is checked by state before upload.

## Consequences

A Gradle publishing plugin of a third party is avoided; the format is checked by `artefacts.py` before upload.
