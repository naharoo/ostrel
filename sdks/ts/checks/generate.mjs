// Generates what the checks compile against: the protobuf-es output of the shared contracts, the golden stubs of
// `ostrel-codegen` copied beside it, and the usage the codegen tests wrote for them. Needs `protoc` (PROTOC names it).
import { execFileSync } from 'node:child_process';
import { cpSync, mkdirSync, rmSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, '../../..');
const out = join(here, '.gen');
const plugin = resolve(here, '../node_modules/.bin/protoc-gen-es');
const protoc = process.env.PROTOC ?? 'protoc';
const golden = join(root, 'crates/ostrel-codegen/tests/golden');

rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });

function generate(include, files) {
  try {
    execFileSync(
      protoc,
      [
        ...include.flatMap((path) => ['-I', path]),
        `--plugin=protoc-gen-es=${plugin}`,
        `--es_out=${out}`,
        '--es_opt=target=ts,import_extension=js',
        ...files,
      ],
      { stdio: 'inherit' },
    );
  } catch (error) {
    throw new Error(
      `protoc could not generate the messages of the contracts (set PROTOC to its path): ${error.message}`,
    );
  }
}

generate(
  [join(root, 'proto/examples'), join(root, 'proto')],
  [
    join(root, 'proto/examples/acme/orders/v1/orders.proto'),
    join(root, 'proto/ostrel/options.proto'),
  ],
);
generate(
  [join(root, 'crates/ostrel-codegen/tests/fixtures'), join(root, 'proto')],
  [join(root, 'crates/ostrel-codegen/tests/fixtures/acme/keys/v1/keys.proto')],
);
cpSync(
  join(golden, 'ts/acme/orders/v1/orders_ostrel.ts'),
  join(out, 'acme/orders/v1/orders_ostrel.ts'),
);
cpSync(
  join(golden, 'ts-keys/acme/keys/v1/keys_ostrel.ts'),
  join(out, 'acme/keys/v1/keys_ostrel.ts'),
);
cpSync(
  join(root, 'crates/ostrel-codegen/tests/ts-check/usage_check.ts'),
  join(out, 'acme/orders/v1/usage_check.ts'),
);
