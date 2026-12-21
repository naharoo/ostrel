// The TypeScript consumer of the harness: the stubs of `contract/` written by the generator of the release, called
// and served through the installed `@naharoo/ostrel-sdk` package.
//
// `describe <file>` writes the descriptor set of the contract; `respond` and `call` take `--endpoint <url>
// --client-id <id> --secret <secret>`, `respond` also `--group <name>`, `call` also `--text`, `--numbers`
// (comma separated) and `--blob-hex`.
import { writeFileSync } from 'node:fs';
import { create, fromBinary } from '@bufbuild/protobuf';
import { FileDescriptorSetSchema } from '@bufbuild/protobuf/wkt';
import * as ostrel from '@naharoo/ostrel-sdk';
import * as pb from '../generated/consumer/words/v1/words_pb.js';
import * as words from '../generated/consumer/words/v1/words_ostrel.js';

const CALL_TIMEOUT_MS = 60_000;
const DRAIN_TIMEOUT_MS = 3_000;

function say(line: string): void {
  console.log(line);
}

// The enum the generator of protobuf-es writes drops a prefix of its values' names when what is left is an identifier,
// and a name that begins with a digit is not: the descriptor set of the stub holds the name as the contract spells it.
function runName(): string {
  const descriptors = fromBinary(FileDescriptorSetSchema, words.DESCRIPTOR_SET);
  const run = descriptors.file.flatMap((file) => file.enumType).find((enumType) => enumType.name === 'Run');
  return run?.value[0]?.name ?? '';
}

function flags(args: readonly string[]): Map<string, string> {
  const read = new Map<string, string>();
  for (let at = 0; at < args.length; at += 2) {
    const flag = args[at] ?? '';
    if (!flag.startsWith('--')) {
      throw new Error(`\`${flag}\` is not a flag`);
    }
    const value = args[at + 1];
    if (value === undefined) {
      throw new Error(`\`${flag}\` needs a value`);
    }
    read.set(flag.slice(2), value);
  }
  return read;
}

function flag(read: Map<string, string>, name: string): string {
  const value = read.get(name);
  if (value === undefined) {
    throw new Error(`\`--${name}\` is missing`);
  }
  return value;
}

function connected(read: Map<string, string>): Promise<ostrel.Ostrel> {
  return ostrel.connect({
    endpoint: ostrel.Endpoint.parse(flag(read, 'endpoint')),
    auth: 'client_secret',
    clientId: ostrel.ClientId.parse(flag(read, 'client-id')),
    clientSecret: ostrel.ClientSecret.of(flag(read, 'secret')),
  });
}

const reverser: words.WordsHandler = {
  reverse(_ctx, request) {
    say(`handled ${request.text}`);
    return Promise.resolve(
      create(pb.ReverseReplySchema, {
        reversed: Array.from(request.text).reverse().join(''),
        sum: BigInt(request.numbers.reduce((total, number) => total + number, 0)),
        blobReversed: Uint8Array.from(request.blob).reverse(),
        answeredBy: ostrel.SDK_NAME,
      }),
    );
  },
};

async function respond(read: Map<string, string>): Promise<void> {
  const stopping = new AbortController();
  process.on('SIGTERM', () => {
    stopping.abort();
  });
  const client = await connected(read);
  const serving = client
    .serve(words.wordsHandlers(reverser))
    .only([words.Words.REVERSE])
    .group(flag(read, 'group'))
    .capacity(4)
    .drainTimeoutMs(DRAIN_TIMEOUT_MS);
  const announcing = serving.ready().wait().then(
    () => {
      say('ready');
    },
    (notReady: unknown) => {
      say(`not ready: ${String(notReady)}`);
    },
  );
  await serving.runUntil(stopping.signal);
  await announcing;
}

async function call(read: Map<string, string>): Promise<void> {
  const client = await connected(read);
  const answered = await new words.WordsClient(client).reverse(
    create(pb.ReverseRequestSchema, {
      text: flag(read, 'text'),
      numbers: flag(read, 'numbers')
        .split(',')
        .map((number) => Number.parseInt(number, 10)),
      blob: Uint8Array.from(Buffer.from(flag(read, 'blob-hex'), 'hex')),
    }),
    { throwOnError: true, timeoutMs: CALL_TIMEOUT_MS },
  );
  say(
    `reply reversed=${answered.reversed} sum=${answered.sum} blob=${Buffer.from(answered.blobReversed).toString('hex')} ` +
      `by=${answered.answeredBy} run=${runName()}`,
  );
}

async function main(args: readonly string[]): Promise<void> {
  const [command, ...rest] = args;
  switch (command) {
    case undefined:
      throw new Error('a command: describe, respond or call');
    case 'describe': {
      const [file] = rest;
      if (file === undefined || rest.length !== 1) {
        throw new Error('describe needs the file to write');
      }
      writeFileSync(file, words.DESCRIPTOR_SET);
      return;
    }
    case 'respond':
      return respond(flags(rest));
    case 'call':
      return call(flags(rest));
    default:
      throw new Error(`\`${command}\` is not a command of the consumer`);
  }
}

main(process.argv.slice(2)).then(
  () => {
    process.exit(0);
  },
  (failed: unknown) => {
    console.error(failed instanceof Error ? failed.message : String(failed));
    process.exit(1);
  },
);
