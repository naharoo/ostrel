import { entryServing, handlerParts, type Handlers, type OpShape } from '../ops.js';
import { parseOpId, OpIdError } from './op-id.js';
import { ServeError } from './serve-error.js';
import type { Serving } from './serving.js';
import { instanceOf, must } from '../must.js';
import { sortedOps } from '../order.js';

const ALGORITHM_PREFIX = 'sha256:';
const DIGEST_LENGTH = 64;
const LOWERCASE_HEX = /^[0-9a-f]$/u;

/** Why the handlers of a responder cannot be served. */
export class HandlersError extends ServeError {
  override readonly name: string = 'HandlersError';

  constructor(message: string) {
    super('handlers', message);
  }
}

function contentHashError(hash: string): string | undefined {
  if (!hash.startsWith(ALGORITHM_PREFIX)) {
    return `content hash must start with \`${ALGORITHM_PREFIX}\``;
  }
  const digest = Array.from(hash.slice(ALGORITHM_PREFIX.length));
  const bad = digest.find((character) => !LOWERCASE_HEX.test(character));
  if (bad !== undefined) {
    return `content hash digest may contain only lowercase hex digits, found '${bad}' at character ${String(digest.indexOf(bad))}`;
  }
  return digest.length === DIGEST_LENGTH
    ? undefined
    : `content hash digest is ${String(digest.length)} characters long, expected ${String(DIGEST_LENGTH)}`;
}

/** The handler of one op, as the runtime runs it. */
export interface Handler {
  readonly op: string;
  readonly contract: string;
  readonly shape: OpShape;
  readonly run: Serving['run'];
}

/** The handlers of the ops of one contract, with the contract they were generated from. */
export class HandlerSet {
  readonly contentHash: string;
  readonly descriptorSet: Uint8Array;
  readonly #byOp: ReadonlyMap<string, Handler>;

  constructor(contentHash: string, descriptorSet: Uint8Array, byOp: ReadonlyMap<string, Handler>) {
    this.contentHash = contentHash;
    this.descriptorSet = descriptorSet;
    this.#byOp = byOp;
  }

  /** The ops that have a handler, in op id order. */
  ops(): string[] {
    return sortedOps([...this.#byOp.keys()]);
  }

  handler(op: string): Handler | undefined {
    return this.#byOp.get(op);
  }
}

function handlerOf(serving: Serving): Handler {
  try {
    return {
      op: serving.op,
      contract: parseOpId(serving.op).contract,
      shape: serving.shape,
      run: (ctx, start) => serving.run(ctx, start),
    };
  } catch (error) {
    throw new HandlersError(
      `\`${serving.op}\` is no op id: ${must(error, instanceOf(OpIdError)).message}`,
    );
  }
}

/** The set the handlers make, or the {@link HandlersError} that says why they are none. */
export function handlerSetOf(handlers: Handlers): HandlerSet {
  const byOp = new Map<string, Handler>();
  const [first, ...later] = handlerParts(handlers);
  for (const part of [first, ...later]) {
    const unreadable = contentHashError(part.contentHash);
    if (unreadable !== undefined) {
      throw new HandlersError(`the content hash of the contract is unreadable: ${unreadable}`);
    }
    if (part.entries.length === 0) {
      throw new HandlersError('no handler is given to serve');
    }
    if (part.contentHash !== first.contentHash) {
      throw new HandlersError(
        `the handlers belong to two contracts, \`${first.contentHash}\` and \`${part.contentHash}\``,
      );
    }
    for (const entry of part.entries) {
      const handler = handlerOf(entryServing(entry));
      if (byOp.has(handler.op)) {
        throw new HandlersError(`the op \`${handler.op}\` has two handlers`);
      }
      byOp.set(handler.op, handler);
    }
  }
  return new HandlerSet(first.contentHash, first.descriptorSet, byOp);
}
