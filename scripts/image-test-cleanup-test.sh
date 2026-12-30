#!/usr/bin/env sh
# Checks that scripts/image-test.sh removes the node container it started on every way out: a failure and a
# termination. A stub `docker` and `curl` stand in for both, and the stub records the calls it is given.
# Usage: scripts/image-test-cleanup-test.sh
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT INT TERM

mkdir "$work/bin"
cat > "$work/bin/docker" <<'STUB'
#!/usr/bin/env sh
echo "$*" >> "$STUB_LOG"
case "$1" in
    image) echo "65532:65532" ;;
    run)
        case "$*" in
            *--version*) echo "ostrel 1.0.0" ;;
            *keygen*) echo "keys" ;;
            *"-c true"*) exit 1 ;;
            *" -d "*) touch "$STUB_STARTED" ;;
        esac
        ;;
    port) echo "127.0.0.1:49152" ;;
    inspect) echo "true" ;;
esac
STUB
cat > "$work/bin/curl" <<'STUB'
#!/usr/bin/env sh
echo 503
STUB
chmod +x "$work/bin/docker" "$work/bin/curl"

removed_after() {
    signal=$1
    STUB_LOG="$work/log-$signal"
    STUB_STARTED="$work/started-$signal"
    export STUB_LOG STUB_STARTED
    : > "$STUB_LOG"
    PATH="$work/bin:$PATH" sh "$root/scripts/image-test.sh" ostrel:test 1.0.0 > /dev/null 2>&1 &
    pid=$!
    waited=0
    until [ -e "$STUB_STARTED" ]; do
        waited=$((waited + 1))
        [ "$waited" -lt 600 ] || { echo "the script never started its container" >&2; exit 1; }
        sleep 0.1
    done
    kill -s "$signal" "$pid"
    ended=0
    while kill -0 "$pid" 2> /dev/null; do
        ended=$((ended + 1))
        if [ "$ended" -ge 300 ]; then
            kill -s KILL "$pid" 2> /dev/null || true
            wait "$pid" 2> /dev/null || true
            echo "FAIL: the script outlived $signal" >&2
            exit 1
        fi
        sleep 0.1
    done
    wait "$pid" || true
    grep -q '^rm -f ostrel-image-test-' "$STUB_LOG"
}

for signal in TERM HUP; do
    removed_after "$signal" || { echo "FAIL: the container is left behind by $signal" >&2; exit 1; }
done
echo "ok: the container is removed on TERM and HUP"
