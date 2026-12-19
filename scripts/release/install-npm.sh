#!/usr/bin/env sh
# Installs the packed npm packages of a release into an empty project and loads both, so that what was checked as
# a tarball is also installed and imported as a consumer would. Reads only the registry's other dependencies;
# the two packages come from the tarballs. Sends nothing anywhere.
# Usage: scripts/release/install-npm.sh <directory of the .tgz files>
set -eu

version=$(sh "$(dirname "$0")/../workspace-version.sh")
case ${1:?usage: install-npm.sh <directory of the .tgz files>} in
    /*) tarballs=$1 ;;
    *) tarballs=$PWD/$1 ;;
esac
consumer=$(mktemp -d)
trap 'rm -rf "$consumer"' EXIT INT TERM
cd "$consumer"
printf '{"name":"consumer","private":true,"type":"module"}\n' > package.json
npm install --no-audit --no-fund --ignore-scripts \
    "$tarballs/naharoo-ostrel-sdk-$version.tgz" "$tarballs/naharoo-ostrel-testkit-$version.tgz"
cat > check.mjs <<'CHECK'
import { readFileSync } from 'node:fs';
const version = process.argv[2];
for (const name of ['sdk', 'testkit']) {
  const installed = JSON.parse(readFileSync(`node_modules/@naharoo/ostrel-${name}/package.json`, 'utf8'));
  if (installed.version !== version) {
    throw new Error(`@naharoo/ostrel-${name} installed at ${installed.version}, not ${version}`);
  }
  const loaded = await import(`@naharoo/ostrel-${name}`);
  if (Object.keys(loaded).length === 0) {
    throw new Error(`@naharoo/ostrel-${name} exports nothing`);
  }
  console.log(`install-npm: @naharoo/ostrel-${name}@${installed.version} loads and exports ${Object.keys(loaded).join(', ')}`);
}
CHECK
node check.mjs "$version"
