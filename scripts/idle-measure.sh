#!/usr/bin/env sh
# Measures the release image idle on Redis: one node on a Redis container, ready, no caller and no Responder, its
# memory and CPU read from `docker stats` every five seconds for a minute. A measurement, not a test: nothing is
# asserted. Usage: scripts/idle-measure.sh <image>  (the numbers print one sample per line, then a summary)
set -eu

image=$1
samples=12
interval=5
network=ostrel-idle-$$
workdir=$(mktemp -d)
cleanup() {
    trap '' EXIT INT TERM HUP
    docker rm -f ostrel-idle-node ostrel-idle-redis >/dev/null 2>&1 || true
    docker network rm "$network" >/dev/null 2>&1 || true
    rm -rf "$workdir"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM HUP

docker network create "$network" >/dev/null
docker run -d --name ostrel-idle-redis --network "$network" redis:7.0-alpine >/dev/null
polls=0
until [ "$(docker exec ostrel-idle-redis redis-cli ping 2>/dev/null || true)" = "PONG" ]; do
    polls=$((polls + 1)); [ "$polls" -lt 150 ] || { echo "redis did not start" >&2; exit 1; }
    sleep 0.2
done

keys=$(docker run --rm "$image" keygen --kind signing --alg ES256)
cat > "$workdir/ostrel.yaml" <<YAML
cluster:
  name: idle
backend:
  kind: redis
  redis:
    url_env: OSTREL_REDIS_URL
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
run_node() {
    command=$1
    shift
    docker run "$@" --network "$network" -e OSTREL_SIGNING_KEYS="$keys" \
        -e OSTREL_REDIS_URL=redis://ostrel-idle-redis:6379 \
        -v "$workdir/ostrel.yaml:/etc/ostrel/ostrel.yaml:ro" "$image" "$command"
}
run_node migrate --rm >/dev/null
run_node serve -d --name ostrel-idle-node -p 127.0.0.1::9090 >/dev/null
ops=$(docker port ostrel-idle-node 9090/tcp | head -n 1 | sed 's/.*://')
polls=0
until [ "$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$ops/readyz" || true)" = "200" ]; do
    polls=$((polls + 1)); [ "$polls" -lt 300 ] || { docker logs ostrel-idle-node >&2; echo "not ready" >&2; exit 1; }
    sleep 0.2
done

i=0
while [ "$i" -lt "$samples" ]; do
    sleep "$interval"
    docker stats --no-stream --format '{{.CPUPerc}} {{.MemUsage}} {{.PIDs}}' ostrel-idle-node
    i=$((i + 1))
done
