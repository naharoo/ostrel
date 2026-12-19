// The golden stubs against the real runtime: generates the contracts' messages, type-checks the stubs and the usage
// written for them (`tsc`, which fails if a `@ts-expect-error` stops being an error), then runs a stub through a real
// client against a scripted gateway. Run after `npm run build`.
import { execFileSync } from 'node:child_process';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const bin = (name) => resolve(here, '../node_modules/.bin', name);
const run = (command, args) =>
  execFileSync(command, args, { cwd: resolve(here, '..'), stdio: 'inherit' });

run('node', [resolve(here, 'generate.mjs')]);
run(bin('tsc'), ['-p', resolve(here, 'tsconfig.json')]);
run(bin('vitest'), ['run', '--config', resolve(here, 'vitest.config.ts')]);
