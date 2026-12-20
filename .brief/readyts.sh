set -u
echo READYTS-START
echo "tip=$(cat /work/.brief/tip.txt)"
echo "JUST=$(command -v just || echo none)"; node --version; echo "openssl=$(command -v openssl || echo none)"
rm -rf /work/sdks/ts/node_modules /work/sdks/ts/coverage
echo "COLD: node_modules entries now $(ls /work/sdks/ts/node_modules 2>/dev/null | wc -l)"
OUT=/tmp/readyts.out
if command -v just >/dev/null 2>&1; then
  echo "RUN: just ready-ts"; (cd /work && just ready-ts) > $OUT 2>&1; code=$?
else
  echo "RUN: cd sdks/ts && npm ci && npm run ready (the recipe of ready-ts; just is not in the container)"
  (cd /work/sdks/ts && npm ci --no-audit --no-fund && npm run ready) > $OUT 2>&1; code=$?
fi
sed 's/\x1b\[[0-9;]*m//g' $OUT | grep -vE "^ ✓|^\s*$" | tail -120
echo "READYTS-EXIT $code"
echo END
