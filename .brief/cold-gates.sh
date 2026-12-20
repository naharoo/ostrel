set -u
echo "=== branch under test"; cd /work && git log --oneline -1

echo "=== [1/3] TypeScript, cold: no node_modules, no dist"
cd /work/sdks/ts
rm -rf node_modules packages/*/dist conformance/dist
find . -name "*.tsbuildinfo" -delete 2>/dev/null
npm ci --no-audit --no-fund > /tmp/ts-ci.log 2>&1; echo "TS-NPM-CI $?"
npm run ready > /tmp/ts-ready.log 2>&1; echo "TS-READY $?"
grep -E "Test Files|Tests  |All files" /tmp/ts-ready.log | tail -4

echo "=== [2/3] Python, cold: no venv, no generated fixtures"
cd /work/sdks/python
rm -rf .venv fixtures/generated fixtures/caller fixtures/responder
./ready.sh > /tmp/py-ready.log 2>&1; echo "PY-READY $?"
grep -E "passed|TOTAL |coverage: every" /tmp/py-ready.log | tail -3

echo "=== [3/3] Rust, cold: a target directory of its own"
cd /work
export CARGO_TARGET_DIR=/tmp/cold-target
just ready > /tmp/rust-ready.log 2>&1; echo "RUST-READY $?"
tail -20 /tmp/rust-ready.log
