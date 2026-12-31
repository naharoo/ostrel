#!/usr/bin/env sh
# Runs the release image as a container on a read-only root filesystem and checks what a cluster relies on: it is
# not root and has no shell, its version is the workspace's, `ostrel serve` becomes ready on its ops port and
# answers the probes, and a SIGTERM drains it to an exit code of zero within the grace period. Every wait is a
# bounded poll of a condition.
# Usage: scripts/image-test.sh <image> <expected-version>
# Environment: IMAGE_PLATFORM runs the image as that platform (an image of the other architecture, under emulation);
# READY_WITHIN is the seconds the node is given to become ready, 60 by default.
set -eu

image=$1
expected_version=$2
ready_within=${READY_WITHIN:-60}
grace=30

fail() { echo "image-test: $*" >&2; exit 1; }

# `docker run` as the platform the image was built for, when one is named.
run() { docker run ${IMAGE_PLATFORM:+--platform "$IMAGE_PLATFORM"} "$@"; }

container=ostrel-image-test-$$-$(od -An -N4 -tx1 /dev/urandom | tr -d ' \n')
workdir=$(mktemp -d)
cleanup() {
    trap '' EXIT INT TERM HUP
    docker rm -f "$container" >/dev/null 2>&1 || true
    rm -rf "$workdir"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM HUP

[ "$(docker image inspect --format '{{.Config.User}}' "$image")" = "65532:65532" ] \
    || fail "the image's user is not 65532:65532"

[ "$(run --rm --read-only "$image" --version)" = "ostrel $expected_version" ] \
    || fail "ostrel --version is not 'ostrel $expected_version'"

if run --rm --read-only --entrypoint /bin/sh "$image" -c true >/dev/null 2>&1; then
    fail "the image has a shell"
fi

keys=$(run --rm --read-only "$image" keygen --kind signing --alg ES256)
cat > "$workdir/ostrel.yaml" <<YAML
cluster:
  name: image-test
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 0.0.0.0:7700
control:
  bind: 0.0.0.0:7790
ops:
  bind: 0.0.0.0:9090
auth:
  client:
    issuer: https://ostrel.internal.example.com
    signing_keys_env: OSTREL_SIGNING_KEYS
YAML
chmod 0644 "$workdir/ostrel.yaml"

run -d --name "$container" --read-only -p 127.0.0.1::9090 -e OSTREL_SIGNING_KEYS="$keys" \
    -v "$workdir/ostrel.yaml:/etc/ostrel/ostrel.yaml:ro" "$image" >/dev/null
published=$(docker port "$container" 9090/tcp) || fail "docker port could not read the published ops port of $container"
ops=$(printf '%s\n' "$published" | head -n 1 | sed 's/.*://')
[ -n "$ops" ] || fail "docker port names no port for the ops port of $container"

polls=0
until [ "$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$ops/readyz" || true)" = "200" ]; do
    [ "$(docker inspect --format '{{.State.Running}}' "$container")" = "true" ] \
        || { docker logs "$container" >&2; fail "the container stopped before it was ready"; }
    polls=$((polls + 1))
    [ "$polls" -lt $((ready_within * 5)) ] || { docker logs "$container" >&2; fail "not ready within ${ready_within}s"; }
    sleep 0.2
done
[ "$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$ops/livez")" = "200" ] || fail "/livez is not 200"

uid=$(docker top "$container" -o pid,user | sed -n 2p | awk "{print \$2}" | tr -d ' ')
case "$uid" in
    65532 | nonroot) ;;
    *) fail "the process runs as '$uid', not as 65532 (nonroot)" ;;
esac

docker kill --signal TERM "$container" >/dev/null
polls=0
while [ "$(docker inspect --format '{{.State.Running}}' "$container")" = "true" ]; do
    polls=$((polls + 1))
    [ "$polls" -lt $((grace * 5)) ] || fail "the container did not exit within ${grace}s of SIGTERM"
    sleep 0.2
done
stopped=$(docker inspect --format '{{.State.ExitCode}}' "$container")
[ "$stopped" = "0" ] || { docker logs "$container" >&2; fail "the container exited with $stopped after SIGTERM"; }

echo "image-test: ok ($image, uid $uid, ready, drained on SIGTERM with exit 0)"
