#!/usr/bin/env sh
# Tests the part of scripts/image-test.sh that reads the node's published ops port, against a `docker` and a `curl`
# that answer from files. What a case proves is that a `docker port` that fails, or that names no port, stops the
# script at once and says so, and that a port it names is the one the readiness poll asks. No case reaches a daemon
# or a network. Usage: scripts/image-test-test.sh
set -eu

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT INT TERM

failures=0
cases=0

fail() {
    echo "FAIL: $1" >&2
    failures=$((failures + 1))
}

stubs="$work/stubs"
state="$work/state"
mkdir -p "$stubs" "$state"

# `docker port` fails when $state/port-fails exists and answers with the contents of $state/port-answer; the node
# is never running, so a script that gets past the port ends at "stopped before it was ready".
cat > "$stubs/docker" <<STUB
#!/usr/bin/env sh
case "\$1" in
    image) echo "65532:65532" ;;
    run)
        case "\$*" in
            *--version*) echo "ostrel 1.2.3" ;;
            *--entrypoint*) exit 1 ;;
            *keygen*) echo "keys" ;;
            *" -d "*) echo "container-1" ;;
        esac
        ;;
    port)
        if [ -f "$state/port-fails" ]; then echo "Error: No such container" >&2; exit 1; fi
        cat "$state/port-answer"
        ;;
    inspect) echo "false" ;;
    logs | rm) ;;
    *) exit 2 ;;
esac
STUB
cat > "$stubs/curl" <<STUB
#!/usr/bin/env sh
echo "\$*" >> "$state/curl-calls"
printf '000'
STUB
chmod +x "$stubs/docker" "$stubs/curl"

# run_case — runs the script and leaves its exit status in $status and its stderr in $work/stderr.
run_case() {
    cases=$((cases + 1))
    rm -f "$state/curl-calls"
    status=0
    PATH="$stubs:$PATH" READY_WITHIN=1 sh "$here/image-test.sh" image:test 1.2.3 > /dev/null 2> "$work/stderr" || status=$?
}

touch "$state/port-fails"
printf '127.0.0.1:4242\n' > "$state/port-answer"
run_case
[ "$status" -ne 0 ] || fail "a docker port that fails did not fail the script"
grep -q 'docker port' "$work/stderr" || fail "a docker port that fails was not named: $(cat "$work/stderr")"
[ ! -f "$state/curl-calls" ] || fail "a docker port that fails still polled readiness: $(cat "$state/curl-calls")"

rm -f "$state/port-fails"
: > "$state/port-answer"
run_case
[ "$status" -ne 0 ] || fail "a docker port that names no port did not fail the script"
grep -q 'no port' "$work/stderr" || fail "a docker port that names no port was not said: $(cat "$work/stderr")"
[ ! -f "$state/curl-calls" ] || fail "an empty port still polled readiness: $(cat "$state/curl-calls")"

printf '0.0.0.0:4242\n[::]:4243\n' > "$state/port-answer"
run_case
grep -q 'stopped before it was ready' "$work/stderr" || fail "a named port did not reach the readiness poll: $(cat "$work/stderr")"
grep -q 'http://127.0.0.1:4242/readyz' "$state/curl-calls" || fail "readiness was not asked on the first port: $(cat "$state/curl-calls" 2>/dev/null)"

if [ "$failures" -ne 0 ]; then
    echo "image-test-test: $failures failure(s) in $cases case(s)" >&2
    exit 1
fi
echo "image-test-test: ok ($cases cases)"
