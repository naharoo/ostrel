// Fails when a dependency that ships has a licence outside the permissive list of the repository's policy.
// What ships is every package reachable from a workspace package without its development dependencies;
// build and test tooling is not shipped and is not checked here.
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';

const ALLOWED = [
  'MIT',
  'Apache-2.0',
  'BSD-2-Clause',
  'BSD-3-Clause',
  'ISC',
  'Zlib',
  'Unicode-3.0',
  'Unicode-DFS-2016',
  'CC0-1.0',
];

// A listing given as an argument is what the check reads instead of asking npm, so that its own tests can hand it
// one; nothing but a test passes it.
const given = process.argv[2];
const listing = JSON.parse(
  given === undefined
    ? execFileSync('npm', ['ls', '--omit=dev', '--all', '--json', '--long'], {
        encoding: 'utf8',
        maxBuffer: 64 * 1024 * 1024,
      })
    : readFileSync(given, 'utf8'),
);

function declaredLicence(details) {
  const { license } = details;
  if (typeof license === 'string') {
    return license;
  }
  if (license !== null && typeof license === 'object' && typeof license.type === 'string') {
    return license.type;
  }
  return 'UNKNOWN';
}

function isPermitted(expression) {
  const alternatives = expression.replace(/[()]/g, '').split(/\s+(?:OR|AND)\s+/);
  return /\sAND\s/.test(expression)
    ? alternatives.every((licence) => ALLOWED.includes(licence))
    : alternatives.some((licence) => ALLOWED.includes(licence));
}

const shipped = new Map();
function visit(dependencies) {
  for (const [name, details] of Object.entries(dependencies ?? {})) {
    if (!name.startsWith('@naharoo/') && !shipped.has(`${name}@${details.version}`)) {
      shipped.set(`${name}@${details.version}`, declaredLicence(details));
    }
    visit(details.dependencies);
  }
}
visit(listing.dependencies);

const refused = [...shipped].filter(([, licence]) => !isPermitted(licence));
for (const [name, licence] of refused) {
  console.error(`licences: ${name} is licensed ${licence}, which the policy does not permit`);
}
if (refused.length > 0) {
  process.exit(1);
}
// A check that examined nothing reports exactly what one that examined everything and found it clean reports, so
// finding no package at all is a failure of the check and not a licence the policy permits.
if (shipped.size === 0) {
  console.error('licences: no shipped package was found in the listing, so nothing was checked');
  process.exit(1);
}
console.log(`licences: ${String(shipped.size)} shipped packages, every licence permitted`);
