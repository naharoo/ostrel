set -u
echo FULL125-START tip=142f7dc92676f8875f0b41f58abe7e732a92c5fe
cd /work/sdks/ts && npm ci --no-audit --no-fund >/dev/null 2>&1
echo BUILD-TS-START; npm run build 2>&1 | tail -3; echo BUILD-TS-END
echo CHECK-DIST responders=$(grep -c Responders /work/sdks/ts/conformance/dist/driver.js) oldmsg=$(grep -c "not built in this version" /work/sdks/ts/conformance/dist/driver.js)
cd /work && cargo build --locked --package ostrel-sdk-conformance --bins 2>&1 | tail -2
T=${CARGO_TARGET_DIR:-target}
echo SCENARIOS-START count=$(find sdks/conformance/scenarios -name '*.yaml' | wc -l)
$T/debug/ostrel-sdk-conformance run --driver "node /work/sdks/ts/conformance/dist/main.js" --scenarios sdks/conformance/scenarios 2>&1
echo "SCENARIOS-EXIT $?"
echo END
