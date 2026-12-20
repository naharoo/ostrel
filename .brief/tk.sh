set -u
echo TK-START
cd /work/sdks/ts && npm ci --no-audit --no-fund >/dev/null 2>&1
npx vitest run packages/testkit 2>&1 | sed 's/\x1b\[[0-9;]*m//g' | grep -E "FAIL|Tests |Test Files|×" | head -30
echo END
