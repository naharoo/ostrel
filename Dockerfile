# syntax=docker/dockerfile:1
# The release image: the prebuilt static binary of `just dist` on distroless, with no shell and no package
# manager. Build it with `just image`; the build context is the repository, of which .dockerignore lets in dist/.

ARG TARGETARCH

FROM scratch AS binary-amd64
COPY dist/ostrel-x86_64-unknown-linux-musl /ostrel

FROM scratch AS binary-arm64
COPY dist/ostrel-aarch64-unknown-linux-musl /ostrel

FROM binary-${TARGETARCH} AS binary

# The multi-arch index of gcr.io/distroless/static:nonroot, pinned by digest; the user 65532 is its own.
FROM gcr.io/distroless/static:nonroot@sha256:8ce6dd87e9823c5b48dcfb2c8604714ccb351ce59607327bcc4957448da279b5

ARG VERSION
ARG REVISION
LABEL org.opencontainers.image.title="ostrel" \
      org.opencontainers.image.description="Ostrel, an RPC gateway" \
      org.opencontainers.image.source="https://github.com/naharoo/ostrel" \
      org.opencontainers.image.licenses="Apache-2.0" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}"

COPY --from=binary --chmod=0555 /ostrel /usr/local/bin/ostrel

USER 65532:65532
EXPOSE 7700 7710 7790 9090
ENTRYPOINT ["/usr/local/bin/ostrel"]
CMD ["serve"]
