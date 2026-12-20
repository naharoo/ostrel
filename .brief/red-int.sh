set -u
cd /work/sdks/ts
echo RED-START
npx prettier --write packages/sdk/src/outcome.test.ts packages/sdk/src/ostrel.broadcast.test.ts >/dev/null 2>&1
echo TSC-START; npx tsc -p packages/sdk 2>&1 | head -30; echo TSC-DONE
echo VITEST-START; npx vitest run packages/sdk/src/outcome.test.ts packages/sdk/src/ostrel.broadcast.test.ts 2>&1 | sed 's/\x1b\[[0-9;]*m//g'; echo VITEST-DONE
echo END
