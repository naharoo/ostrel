#!/usr/bin/env sh
# Tests of bench-env.sh against a stand-in `aws` that serves fixed secrets or fails where a case says so. Nothing here
# reaches a network, a credential or an account.
# Usage: scripts/bench-env_test.sh
set -u

here=$(cd "$(dirname "$0")" && pwd)
script=$here/bench-env.sh
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/bin"
failures=0
cases=0

cat > "$work/bin/aws" << 'FAKE'
#!/usr/bin/env sh
case "$*" in *"$FAKE_FAIL"*) [ -n "${FAKE_FAIL:-}" ] && { echo "fake aws failed on: $*" >&2; exit 254; } ;; esac
case "$*" in
    *"--secret-id $FAKE_EMPTY "*) [ -n "${FAKE_EMPTY:-}" ] && exit 0 ;;
esac
case "$*" in
    *"--secret-id runner-secret "*) printf '%s\n' "rediss://bench-runner:it's-quoted@cache:6379" ;;
    *"--secret-id client-secret "*) printf '%s\n' "client-value" ;;
    *"--secret-id admin-client-secret "*) printf '%s\n' "admin-client-value" ;;
esac
exit 0
FAKE
chmod +x "$work/bin/aws"
cat > "$work/bench.env" << 'ENV'
BENCH_REGION="r-1"
BENCH_RUNNER_URL_SECRET="runner-secret"
BENCH_CLIENT_SECRET_SECRET="client-secret"
BENCH_ADMIN_CLIENT_SECRET_SECRET="admin-client-secret"
ENV

run_script() { # NAME=value assignments for the stand-in, then nothing
    env -i PATH="$work/bin:/usr/bin:/bin" BENCH_ENV_FILE="$work/bench.env" FAKE_FAIL="" FAKE_EMPTY="" "$@" sh "$script" > "$work/out" 2> "$work/err"
    status=$?
}

check() { # name, expected, actual
    cases=$((cases + 1))
    if [ "$2" != "$3" ]; then
        failures=$((failures + 1))
        printf 'FAIL %s\n--- expected\n%s\n--- actual\n%s\n--- stderr\n%s\n' "$1" "$2" "$3" "$(cat "$work/err")"
    fi
}

run_script
check "it exits 0 when every secret is read" 0 "$status"
check "its lines, evaluated in a shell, set the three inputs, a quote in a secret included" \
    "rediss://bench-runner:it's-quoted@cache:6379 client-value admin-client-value" \
    "$(sh -c 'eval "$(cat "$1")"; printf "%s %s %s" "$OSTREL_BENCH_RUNNER_URL" "$OSTREL_BENCH_CLIENT_SECRET" "$OSTREL_BENCH_ADMIN_CLIENT_SECRET"' sh "$work/out")"
check "it prints nothing on stderr" "" "$(cat "$work/err")"

for failing in runner-secret client-secret admin-client-secret; do
    run_script FAKE_FAIL="--secret-id $failing "
    check "it exits non-zero when reading $failing fails" 1 "$status"
    check "it prints no export when reading $failing fails" "" "$(cat "$work/out")"
    check "it names $failing when reading it fails" 1 "$(grep -c "^bench-env: .*$failing" "$work/err")"

    run_script FAKE_EMPTY="$failing"
    check "it exits non-zero when $failing is empty" 1 "$status"
    check "it prints no export when $failing is empty" "" "$(cat "$work/out")"
    check "it names $failing when it is empty" 1 "$(grep -c "^bench-env: .*$failing" "$work/err")"
done

if [ "$failures" -ne 0 ]; then
    printf '%s of %s checks failed\n' "$failures" "$cases"
    exit 1
fi
printf 'bench-env_test: %s checks passed\n' "$cases"
