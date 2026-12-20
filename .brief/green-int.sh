set -u
cd /work/sdks/ts
echo GREEN-START
npx prettier --write packages/sdk/src >/dev/null 2>&1
echo FULL-START; npx vitest run packages/sdk 2>&1 | sed 's/\x1b\[[0-9;]*m//g'; echo FULL-END
echo TSC-START; npx tsc -p packages/sdk 2>&1; echo "TSC-EXIT $?"; echo ESLINT-START; npx eslint --max-warnings 0 . 2>&1 | grep -v notice; echo ESLINT-DONE
echo GOLDEN-START; npm run check:golden 2>&1 | tail -8; echo GOLDEN-DONE
echo END
