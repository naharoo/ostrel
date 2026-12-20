set -u
echo SCEN-START
cd /work/sdks/ts && npm ci --no-audit --no-fund >/dev/null 2>&1; npm run build 2>&1 | tail -3; echo BUILD-DONE
cd /work && cargo build --locked --package ostrel-sdk-conformance --bins 2>&1 | tail -2
T=${CARGO_TARGET_DIR:-target}
while read -r s; do
  echo "RUN $s"
  $T/debug/ostrel-sdk-conformance run --driver "node /work/sdks/ts/conformance/dist/main.js" --scenarios sdks/conformance/scenarios --scenario "$s" 2>&1
  echo "EXIT $?"
done < /work/.brief/stream-scenarios.txt
echo END
