# 0543. The image test runs every container on a read-only root filesystem and each of its failure branches has been seen to fail

- Status: Accepted. Amends [0533](0533-the-image-is-distroless-static-by-digest-runs-as-65532-serves-with-no-shell-and-carries-oci-labels.md)
- Date: 2026-12-16

## Context

`serve` writes nothing to disk and the deployment examples mount the root read-only, but the image test did not run that way, and several of its failure branches had never been seen to fail.

## Decision

`scripts/image-test.sh` passes `--read-only` to every `docker run`. Its branches were each seen to fail: the shell check (with an entry point that exists), a non-zero exit after SIGTERM (a KILL instead, exit 137), the readiness bound (a probe that never answers 200), the version (a wrong expected version), together with the user check and the command that exits at once seen earlier; the tag-against-version step of `release.yml` and the ancestor check were run by hand with a wrong tag and a commit off master; the static-link test of `just dist` was shown to reject a dynamically linked binary.

## Consequences

An image that needs to write to its root filesystem fails the test before a cluster shows it. Not covered by the test: TLS roots, which no path in the image exercises, and a bare `docker run <image>`, which fails with "cannot read config file" and is meant to.
