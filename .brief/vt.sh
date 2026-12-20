cd /work/sdks/ts && npm ci --no-audit --no-fund >/dev/null 2>&1
echo VT-START
npx vitest run 2>&1 | sed 's/\x1b\[[0-9;]*m//g' | grep -E "FAIL|Test Files|Tests " 
echo END
