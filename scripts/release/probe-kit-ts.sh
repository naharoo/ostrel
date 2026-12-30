#!/usr/bin/env sh
# Installs the TypeScript test kit of a version from npm into a project of its own, starts a node through it from the
# image OSTREL_IMAGE names, and connects a client to it.
# Usage: OSTREL_IMAGE=<image> scripts/release/probe-kit-ts.sh <version>
set -eu

version=${1:?usage: probe-kit-ts.sh <version>}
: "${OSTREL_IMAGE:?OSTREL_IMAGE names the image the node is started from}"
unset OSTREL_BIN
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

cd "$work"
printf '{"name":"probe","private":true,"type":"module"}\n' > package.json
npm install --no-audit --no-fund --ignore-scripts "@naharoo/ostrel-sdk@$version" "@naharoo/ostrel-testkit@$version"
cat > probe.mjs <<'PROBE'
import { readFileSync } from 'node:fs';
import { OstrelNode } from '@naharoo/ostrel-testkit';

const [version, image] = [process.argv[2], process.env.OSTREL_IMAGE];
for (const name of ['sdk', 'testkit']) {
  const installed = JSON.parse(readFileSync(`node_modules/@naharoo/ostrel-${name}/package.json`, 'utf8')).version;
  if (installed !== version) {
    throw new Error(`probe-kit-ts: @naharoo/ostrel-${name} is installed at ${installed}, not ${version}`);
  }
}
const node = await OstrelNode.start();
try {
  if (node.source.kind !== 'image' || node.source.reference !== image) {
    throw new Error(`probe-kit-ts: the node came from ${node.source.describe}, not from the image ${image}`);
  }
  await node.client();
} finally {
  await node.stop();
}
console.log(`probe-kit-ts: @naharoo/ostrel-testkit ${version} from npm started a node from ${image} and connected`);
PROBE
node probe.mjs "$version"
