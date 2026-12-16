# 0533. The image is distroless static by digest, runs as 65532, serves with no shell and carries OCI labels

- Status: Accepted. Amended by [0543](0543-the-image-test-runs-every-container-on-a-read-only-root-filesystem-and-each-of-its-failure-branches-has-been-seen-to-fail.md)
- Date: 2026-12-15

## Context

The spec names `gcr.io/distroless/static` as the base. It leaves open the user, the pin, the entry point, and the labels.

## Decision

The base is `gcr.io/distroless/static:nonroot` pinned by the digest of its multi-arch index, so a rebuild of the tag moves nothing. The user is the base's own `65532:65532`, a numeric id a Kubernetes `runAsNonRoot` can verify. The binary is `/usr/local/bin/ostrel`, the entry point, with `serve` as the default command, so a config mounted at the default path is all a pod needs. The image exposes 7700, 7710, 7790 and 9090. It has `org.opencontainers.image.{title,description,source,licenses,version,revision}`; version and revision are build arguments. The Dockerfile copies the prebuilt binary for `TARGETARCH` and compiles nothing, so the binary in the image is the one that was checked.

`scripts/image-test.sh` runs the built image: user, `--version` equal to the workspace version, no shell, `serve` on the memory Backend ready on the ops port (`/readyz`, `/livez` 200), the process running as uid 65532, and SIGTERM ending it with exit code 0 within 30 s. `just image` builds for the local architecture and runs it.

## Consequences

The pin moves only by a commit. No shell means a debug session uses `kubectl debug` with an ephemeral container. `ostrel dev` is loopback only and so is not the image's default or its test.
