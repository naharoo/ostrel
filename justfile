# List the recipes
default:
    @just --list

# Format every crate
fmt:
    cargo fmt --all

# Check formatting without changing files
fmt-check:
    cargo fmt --all --check

# Clippy on every target, with every feature and with the default ones, warnings denied; then the product alone,
# the one build in which no other crate of the workspace turns `test-clock` on
lint:
    cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
    cargo clippy --workspace --all-targets --locked -- -D warnings
    cargo clippy -p ostrel --locked -- -D warnings

# Enforce the crate dependency rules in docs/architecture/dependency-rules.toml
arch:
    cargo xtask arch

# Resolve every intra-repository link of the Markdown files: files, `../` paths and heading anchors
links:
    cargo xtask links

# Fail when a tracked file identifies an AWS account: an account number beside a marker, an ARN with an account id,
# an access key id, or a variables, state or provider lock file; and when .gitignore stops keeping those out
account-guard:
    cargo xtask account-guard

# Hold the user-facing agent skills under skills/ to their rules: frontmatter, limits, the workspace version, and
# links that stay inside a skill
skills:
    cargo xtask skills

# The run of the Postgres Backend's conformance binary: the one set of tests that CI runs apart, in shards
postgres_conformance := 'package(ostrel-backend-postgres) & binary(conformance)'

# Set by the `ready` job of CI, which leaves that run to the `conformance-postgres` jobs; never set locally, where
# `just ready` runs everything
postgres_conformance_elsewhere := env("OSTREL_POSTGRES_CONFORMANCE_IN_SHARDS", "")

test_filter := if postgres_conformance_elsewhere == "" { "all()" } else { "not (" + postgres_conformance + ")" }

# Unit, integration and doc tests, without the end-to-end suite
test:
    cargo nextest run --workspace --all-features --locked --exclude ostrel-e2e --no-tests=warn -E '{{test_filter}}'
    cargo nextest run --package ostrel --locked --no-tests=warn
    cargo test --doc --workspace --all-features --locked

# Tests of one crate, for example: just test-crate ostrel-core
test-crate crate:
    cargo nextest run --package {{crate}} --all-features --locked

# Backend conformance tests
conformance:
    cargo nextest run --workspace --all-features --locked --no-tests=warn -E 'test(/conformance/)'

# One shard of the Postgres Backend's conformance run, which CI plays in parallel, for example: just conformance-postgres-shard 1 4
conformance-postgres-shard shard shards:
    cargo nextest run --package ostrel-backend-postgres --all-features --locked --no-tests=fail -E '{{postgres_conformance}}' --partition count:{{shard}}/{{shards}}

# The fixtures every ported SDK plays the cross-language matrix with, built where the matrix looks for them.
# A run that asks for the matrix (CI, or OSTREL_E2E_POLYGLOT) needs this first; a port adds its recipe here when
# its fixtures land, and a cell whose fixture is missing fails by naming the path.
polyglot-fixtures: polyglot-fixtures-python polyglot-fixtures-ts polyglot-fixtures-java

polyglot-fixtures-python:
    sdks/python/scripts/build-fixtures.sh

polyglot-fixtures-ts:
    sdks/ts/scripts/build-fixtures.sh

polyglot-fixtures-java:
    sdks/java/scripts/build-fixtures.sh

# The Java fixtures as one archive, which one job builds and the jobs that run the matrix unpack where they were
# built: the launchers find their jars beside themselves and the JDK by JAVA_HOME, so nothing else is carried.
java-fixtures-pack archive:
    tar -czf {{archive}} -C sdks/java/fixtures caller responder build/matrix-lib

java-fixtures-unpack archive:
    tar -xzf {{archive}} -C sdks/java/fixtures

# End-to-end tests (needs Docker); arguments go to nextest, for example: just e2e --partition count:1/3
e2e *args:
    cargo nextest run --package ostrel-e2e --all-features --locked --no-tests=warn --test-threads 2 {{args}}

# The demos (need Docker): a caller, three nodes on Redis and a Responder; then a call that survives a killed
# Responder, and a throttle with its retry_after; then a stream held to its window by credits, and a stream whose
# Responder's node is killed; then a public listener over TLS serving a caller that holds a user token alone; then a
# cluster that encrypts payloads, whose Redis holds none of one, an admin's reveal read back from the audit log, an
# MCP list of calls, a private_key_jwt client and the login page of the UI; then calls dispatched and claimed in one
# Backend step on the node that holds the Responder, counted local, and a call on a node that holds none, counted remote
demo:
    cargo build --package ostrel-e2e --bins --locked
    cargo run --package ostrel-e2e --example m1_demo --locked
    cargo run --package ostrel-e2e --example m2_demo --locked
    cargo run --package ostrel-e2e --example m3_demo --locked
    cargo run --package ostrel-e2e --example m4_demo --locked
    cargo run --package ostrel-e2e --example m5_demo --locked
    cargo run --package ostrel-e2e --example m6_demo --locked
    cargo run --package ostrel-e2e --example m7_demo --locked
    cargo run --package ostrel-e2e --example m8_demo --locked

# The protocol conformance scenarios of sdks/conformance played against the driver of one SDK, for example: just sdk-conformance rust
sdk-conformance lang *args:
    #!/usr/bin/env bash
    set -euo pipefail
    target="${CARGO_TARGET_DIR:-target}"
    case "{{lang}}" in
      rust) driver="$target/debug/ostrel-sdk-conformance-rust-driver" ;;
      java)
        (cd sdks/java && ./gradlew --quiet --warning-mode=fail :ostrel-sdk:conformanceDriver)
        driver="$PWD/sdks/java/ostrel-sdk/build/conformance/driver.sh" ;;
      ts)
        (cd sdks/ts && npm ci --no-audit --no-fund && npm run build)
        driver="node $PWD/sdks/ts/conformance/dist/main.js" ;;
      python)
        venv="$PWD/sdks/python/.venv"
        [ -x "$venv/bin/python" ] || {
          python3 -m venv "$venv"
          "$venv/bin/python" -m pip install --quiet --disable-pip-version-check -e sdks/python
        }
        driver="sdks/python/conformance/run-driver.sh" ;;
      *) echo "there is no conformance driver for {{lang}} yet" >&2; exit 2 ;;
    esac
    cargo build --locked --package ostrel-sdk-conformance --bins
    "$target/debug/ostrel-sdk-conformance" run --driver "$driver" --scenarios sdks/conformance/scenarios --junit "$target/sdk-conformance-{{lang}}.xml" {{args}}

# The script that names the image the example tests run against, against stand-ins for docker and just
example-image-test:
    scripts/example-image-test.sh

# The example tests of the Python test kit against the image of this commit, or the image OSTREL_IMAGE names (the one
# image never replaced by another; OSTREL_BIN is ignored)
example-tests-python: example-image-test
    sdks/python/scripts/example-tests.sh

# The example tests of the TypeScript test kit, against the same image
example-tests-ts: example-image-test
    sdks/ts/scripts/example-tests.sh

# The example tests of the Java test kit, against the same image
example-tests-java: example-image-test
    sdks/java/scripts/example-tests.sh

# API docs, rustdoc warnings denied
doc:
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features --locked

# Licences, advisories, bans and sources of every dependency
deny:
    cargo deny check

# Line coverage of the test suite into lcov.info, with a summary (informational, not a gate)
coverage:
    cargo llvm-cov nextest --workspace --all-features --locked --exclude ostrel-e2e --no-tests=warn --no-report
    cargo llvm-cov report --lcov --output-path lcov.info
    cargo llvm-cov report --summary-only

# Benchmarks of the ostrel binary (built with its profiling feature, in a build of its own so that no test-only feature of another crate is switched on in it): real nodes limited to 2 CPUs by affinity over the SDK, on a Redis and on a Postgres (`--backend postgres`, `all`) each limited to 2 vCPU and 3 GiB and on the memory Backend (needs Docker), each benchmark --runs times (default 5) with median and spread, and --connections; asserts no number
bench *args:
    cargo build --release --locked --package ostrel --features profiling
    cargo build --release --locked --package ostrel-e2e --bin ostrel-e2e-responder
    cargo run --release --locked --package ostrel-bench -- {{args}}

# The binary a release ships, built the way the release builds it (the one package, no workspace, so that no
# test-only feature of another member is unified in), and asserted to report `test-clock` and `profiling` off.
# The argument is what cargo is told to build; `just release-check --workspace` is the build the check must refuse.
release-check *build="-p ostrel":
    #!/usr/bin/env sh
    set -eu
    cargo build --release --locked {{build}}
    reported=$("${CARGO_TARGET_DIR:-target}/release/ostrel" version)
    echo "$reported"
    for feature in test_clock profiling; do
        case "$reported" in
            *"\"$feature\":false"*) ;;
            *) echo "release-check: the binary does not report $feature off" >&2; exit 1 ;;
        esac
    done

# The two static binaries a release ships, in dist/, each named by its target, with SHA-256 sums in dist/SHA256SUMS.
# Prerequisites: `zig` and `cargo-zigbuild` on the PATH (CI installs both; the targets come from rust-toolchain.toml).
# Runs the release check against the binary of this machine's own architecture, which the other cannot be run as here.
dist:
    #!/usr/bin/env sh
    set -eu
    rm -rf dist
    mkdir dist
    for target in x86_64-unknown-linux-musl aarch64-unknown-linux-musl; do
        cargo zigbuild --release --locked --package ostrel --features aws-kms --target "$target"
        cp "${CARGO_TARGET_DIR:-target}/$target/release/ostrel" "dist/ostrel-$target"
    done
    scripts/assert-allocator.sh dist/ostrel-*
    (cd dist && sha256sum ostrel-* > SHA256SUMS && cat SHA256SUMS)
    for binary in dist/ostrel-*; do
        file "$binary"
        file "$binary" | grep -Eq 'statically linked|static-pie linked'
        if file "$binary" | grep -q "$(uname -m | sed 's/arm64/ARM aarch64/;s/^aarch64$/ARM aarch64/;s/^x86_64$/x86-64/')"; then
            "$binary" --version
            "$binary" version | tee /dev/stderr | grep -q '"test_clock":false'
            "$binary" version | grep -q '"profiling":false'
        fi
    done

# The release image for this machine's architecture, built from dist/ (run `just dist` first) and tested as a
# container: not root, no shell, ready on its ops port, drained to exit 0 by SIGTERM. Runs where Docker is: the
# host of the build container locally (the binaries come from `just dist` in the container), the one runner in CI.
image:
    scripts/image.sh

# The Responder and the caller that scripts/kind-acceptance.sh runs outside the cluster, as static binaries of this
# machine's architecture in dist/kind/. Same prerequisites as `just dist`.
kind-helpers:
    #!/usr/bin/env sh
    set -eu
    case "$(uname -m)" in
        x86_64) target=x86_64-unknown-linux-musl ;;
        arm64 | aarch64) target=aarch64-unknown-linux-musl ;;
        *) echo "kind-helpers: no target for $(uname -m)" >&2; exit 1 ;;
    esac
    cargo zigbuild --release --locked --package ostrel-e2e --bin ostrel-e2e-kind-caller --bin ostrel-e2e-responder --target "$target"
    rm -rf dist/kind
    mkdir -p dist/kind
    cp "${CARGO_TARGET_DIR:-target}/$target/release/ostrel-e2e-kind-caller" "${CARGO_TARGET_DIR:-target}/$target/release/ostrel-e2e-responder" dist/kind/

# The kind acceptance: the example manifests on a `kind` cluster with the release image (run `just image` and
# `just kind-helpers` first). Needs docker, kind and kubectl; runs where Docker is.
kind-acceptance:
    scripts/kind-acceptance.sh

# Dependencies a crate declares and never uses; installs the pinned tool when the machine lacks it
machete:
    command -v cargo-machete >/dev/null || cargo binstall -y cargo-machete@0.10.1 || cargo install cargo-machete --locked --version 0.10.1
    cargo machete

# Every tracked shell script through the pinned shellcheck, the check CI's release-scripts job runs
shellcheck:
    scripts/shellcheck.sh

# The OpenTofu project of the bench environment, checked without an account: fmt, validate, `tofu test` over mocked
# providers, the inputs a plan asks for, and the reset script's test; installs the pinned OpenTofu
bench-aws-check:
    scripts/bench-aws-check.sh

# The maintainer's: draws the bench environment's client secrets and signing keys here and writes the gitignored
# secrets.auto.tfvars; takes the released image's tag. Changes nothing in AWS.
bench-aws-secrets tag="0.1.0":
    deploy/bench/aws/scripts/bench-aws.sh secrets {{tag}}

# The maintainer's: tofu apply, then the migrate task, then the service's three tasks
bench-aws-up:
    deploy/bench/aws/scripts/bench-aws.sh up

# The migrate task of the bench environment, run once and waited for
bench-aws-migrate:
    deploy/bench/aws/scripts/bench-aws.sh migrate

# The maintainer's: tofu destroy of the bench environment
bench-aws-down:
    deploy/bench/aws/scripts/bench-aws.sh down

# Writes the gitignored SSH config for the bench host over Session Manager, with a key made for the session
bench-aws-ssh:
    deploy/bench/aws/scripts/bench-aws.sh ssh

# The working tree and a revision file to the bench host, over the tunnel `bench-aws-ssh` set up
bench-aws-sync:
    deploy/bench/aws/scripts/bench-aws.sh sync

# The bench host's results into bench-results/, over the same tunnel
bench-aws-pull:
    deploy/bench/aws/scripts/bench-aws.sh pull

# The done-gate of the Rust workspace: everything a change to it must pass
ready: fmt-check lint arch links account-guard skills shellcheck bench-aws-check test doc deny machete

# The gate of the Java SDK in sdks/java (needs JDK 21): spotless, javac with every lint an error, Error Prone,
# JUnit 5, JaCoCo, javadoc and the licences of what ships
ready-java:
    cd sdks/java && ./gradlew --warning-mode=fail ready

# The gate of the TypeScript SDK in sdks/ts (needs Node 22.13 or later): prettier, eslint, tsc --strict, vitest with coverage
# and the licences of what ships
ready-ts:
    cd sdks/ts && npm ci --no-audit --no-fund && npm run ready

# The gate of the Python SDK in sdks/python (needs Python 3.11): ruff, mypy --strict, pytest with coverage and the
# licences of what ships, in a virtual environment of its own
ready-python:
    sdks/python/ready.sh

# Releases a version (`just release 0.2.0`, a leading v allowed): every manifest set to it, the lockfiles
# following, one commit, the annotated tag v<version>, and master and the tag pushed together — the tag starts
# the release workflow. Refuses anything but a clean, up-to-date master and a version whose tag is unspent.
release version:
    scripts/release-test.sh
    scripts/release.sh {{version}}

# Every SDK manifest is at the version of the workspace, and the script that says so is itself tested
sdk-versions:
    scripts/sdk-versions-test.sh
    scripts/sdk-versions.sh

# The scripts that publish, and the checks of what they publish, against stand-ins for every registry: the case of
# each script is what it sends, in what order, and that nothing is sent without the push of a version tag. Reaches
# no network.
release-scripts:
    scripts/release-test.sh
    scripts/release/publish-test.sh
    scripts/release/check-published-test.sh
    scripts/release/check-released-test.sh
    scripts/image-test-cleanup-test.sh
    scripts/image-test-test.sh
    scripts/release/install-crates-test.sh
    python3 -I -m unittest discover -s scripts/release -p 'test_*.py'
    python3 -I -m unittest discover -s scripts/consumers -p 'test_*.py'

# The dry run of the publications that need no Docker, into target/release-dry-run: each package is built as its
# registry would hold it, what is inside is checked against what the release promises, and each is installed into a
# clean consumer. Needs cargo, JDK 21, Node 22, Python 3.11 and gpg; sends nothing anywhere and signs the Maven
# artefacts with a key made for the run.
release-dry-run:
    #!/usr/bin/env sh
    set -eu
    out="${CARGO_TARGET_DIR:-target}/release-dry-run"
    scripts/release/build-crates.sh "$out/crates"
    scripts/release/install-crates.sh "$out/crates"
    scripts/release/package-maven.sh "$out/maven"
    scripts/release/install-maven.sh "$out/maven"
    scripts/release/build-npm.sh "$out/npm"
    scripts/release/install-npm.sh "$out/npm"
    scripts/release/build-python.sh "$out/python"
    scripts/release/install-python.sh "$out/python"

# A Rust consumer made only of the packed crates of a release, calling a responder through three nodes on Redis: the
# crates are packed as the release would hold them, laid out as a local index that replaces the registry, the
# resolution and the stubs are read back, and the exchange is judged by the harness. The node is OSTREL_BIN (a
# binary), else OSTREL_IMAGE (an image), else the released image of this version. Needs Docker; sends nothing.
consume-rust:
    #!/usr/bin/env sh
    set -eu
    out="${CARGO_TARGET_DIR:-target}/consumers"
    scripts/release/build-crates.sh "$out/crates"
    scripts/consumers/consume-rust.sh "$out/crates"

# The harness of `consume-rust` shown unable to pass on what the repository built or without a call: each consumer
# that is wrong in one way must be refused naming it. Needs what `consume-rust` needs.
consume-rust-test:
    #!/usr/bin/env sh
    set -eu
    out="${CARGO_TARGET_DIR:-target}/consumers"
    scripts/release/build-crates.sh "$out/crates"
    scripts/consumers/rust-test.sh "$out/crates"

# A Python consumer made only of the packed wheel of a release, calling a responder through three nodes on Redis: the
# wheel is installed from the artefact directory into an environment of its own, its stubs are written by the
# generator of the released image (OSTREL_IMAGE or the released image; a binary named by OSTREL_BIN is refused for the
# generator), what the interpreter imported is read back, and the exchange is judged by the harness. Needs Docker,
# protoc and Python 3.11; reads PyPI for the dependencies; sends nothing.
consume-python:
    #!/usr/bin/env sh
    set -eu
    out="${CARGO_TARGET_DIR:-target}/consumers"
    scripts/release/build-python.sh "$out/python"
    scripts/consumers/consume-python.sh "$out/python"

# The harness of `consume-python` shown unable to pass on what the repository built or without a call: each consumer
# that is wrong in one way must be refused naming it. Needs what `consume-python` needs.
consume-python-test:
    #!/usr/bin/env sh
    set -eu
    out="${CARGO_TARGET_DIR:-target}/consumers"
    scripts/release/build-python.sh "$out/python"
    scripts/consumers/python-test.sh "$out/python"

# A TypeScript consumer made only of the packed tarball of a release, calling a responder through three nodes on Redis:
# the SDK is installed by npm from the artefact directory into a project of its own, its stubs are written by the
# generator of the released image (OSTREL_IMAGE or the released image; a binary named by OSTREL_BIN is refused for the
# generator), what the compiler read and what Node loaded in every command are read back, and the exchange is judged
# by the harness. Needs Docker, protoc, Node 22 and Python 3.11; reads npm for the dependencies; sends nothing.
consume-ts:
    #!/usr/bin/env sh
    set -eu
    out="${CARGO_TARGET_DIR:-target}/consumers"
    scripts/release/build-npm.sh "$out/npm"
    scripts/consumers/consume-ts.sh "$out/npm"

# The harness of `consume-ts` shown unable to pass on what the repository built or without a call: each consumer
# that is wrong in one way must be refused naming it. Needs what `consume-ts` needs.
consume-ts-test:
    #!/usr/bin/env sh
    set -eu
    out="${CARGO_TARGET_DIR:-target}/consumers"
    scripts/release/build-npm.sh "$out/npm"
    scripts/consumers/ts-test.sh "$out/npm"

# A Java consumer made only of the staged Maven repository of a release, calling a responder through three nodes on
# Redis: the SDK is resolved by Gradle from the staged files into a project of its own, its stubs are written by the
# generator of the released image from a Gradle task (OSTREL_IMAGE or the released image; a binary named by OSTREL_BIN
# is refused for the generator), what the JVM loaded in every command is read back, and the exchange is judged by the
# harness. Needs Docker, protoc, JDK 21, Python 3.11 and gpg; reads Maven Central for the dependencies; sends nothing.
consume-java:
    #!/usr/bin/env sh
    set -eu
    out="${CARGO_TARGET_DIR:-target}/consumers"
    scripts/release/package-maven.sh "$out/maven"
    scripts/consumers/consume-java.sh "$out/maven"

# The harness of `consume-java` shown unable to pass on what the repository built or without a call: each consumer
# that is wrong in one way must be refused naming it. Needs what `consume-java` needs.
consume-java-test:
    #!/usr/bin/env sh
    set -eu
    out="${CARGO_TARGET_DIR:-target}/consumers"
    scripts/release/package-maven.sh "$out/maven"
    scripts/consumers/java-test.sh "$out/maven"

# The dry run of the image publication (run `just dist` first; needs QEMU for arm64 and a buildx builder of the
# docker-container driver, which the OCI exporter needs and the default `docker` driver is not; CI makes one with
# docker/setup-buildx-action, and BUILDX_BUILDER names another by hand): both
# architectures built into an OCI archive in target/release-dry-run/image, whose platforms, labels and user are
# checked. Pushes nothing.
release-dry-run-image:
    scripts/release/build-image.sh "${CARGO_TARGET_DIR:-target}/release-dry-run/image"

# Every gate: the Rust workspace's, each language's, the version line of the SDKs, the publishing scripts and the
# conformance suite played through the command a port's own gate runs
ready-all: ready ready-java ready-ts ready-python sdk-versions release-scripts (sdk-conformance "rust") (sdk-conformance "ts") (sdk-conformance "python") (sdk-conformance "java")

# Everything CI runs
ci: ready e2e demo
