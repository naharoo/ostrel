import { create } from '@bufbuild/protobuf';

import { groupNameError } from '../ids.js';
import { RegisterSchema, type Register } from '../wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { CapacityError, capacityOf } from './credits.js';
import type { HandlerSet } from './handlers.js';
import { InstanceLabelsError, instanceLabels } from './labels.js';
import { OpIdError, parseOpId } from './op-id.js';
import { ServeError } from './serve-error.js';
import { instanceOf, must } from '../must.js';
import { compareUtf8, sortedOps } from '../order.js';

/** The reference a responder correlates the answer to its registration by. */
export const REG_REF = 'registration';

/** How long a draining responder waits for its handlers unless told otherwise. */
export const DEFAULT_DRAIN_TIMEOUT_MS = 30_000;

/** What the builder of a responder was given, before any of it is checked. */
export interface Draft {
  readonly group?: string | undefined;
  readonly only?: readonly string[] | undefined;
  readonly capacity?: number | undefined;
  readonly drainTimeoutMs: number;
  readonly labels: readonly (readonly [string, string])[];
}

/** Why what a responder asks the node to register it for is refused. */
export class RegistrationError extends ServeError {
  override readonly name: string = 'RegistrationError';

  constructor(message: string) {
    super('registration', message);
  }
}

function narrowed(only: readonly string[], set: HandlerSet): string[] {
  if (only.length === 0) {
    throw new RegistrationError('`only` names no op');
  }
  const ops = new Set<string>();
  for (const text of only) {
    try {
      parseOpId(text);
    } catch (error) {
      throw new RegistrationError(
        `\`${text}\` is no op id: ${must(error, instanceOf(OpIdError)).message}`,
      );
    }
    if (set.handler(text) === undefined) {
      throw new RegistrationError(`the handlers serve no op \`${text}\``);
    }
    if (ops.has(text)) {
      throw new RegistrationError(`\`only\` names the op \`${text}\` twice`);
    }
    ops.add(text);
  }
  return sortedOps([...ops]);
}

/**
 * The registration of a responder: the ops it serves in its group, how many invocations it takes on at once, and what
 * it says about itself. A responder can only narrow what a node sends it, never change what a contract means.
 */
export class Registration {
  readonly contract: string;
  readonly group: string;
  readonly ops: readonly string[];
  readonly capacity: number;
  readonly drainTimeoutMs: number;
  readonly #labels: ReadonlyMap<string, string>;
  readonly #descriptorSet: Uint8Array;
  readonly #contentHash: string;

  private constructor(fields: {
    contract: string;
    group: string;
    ops: readonly string[];
    capacity: number;
    labels: ReadonlyMap<string, string>;
    drainTimeoutMs: number;
    descriptorSet: Uint8Array;
    contentHash: string;
  }) {
    this.contract = fields.contract;
    this.group = fields.group;
    this.ops = fields.ops;
    this.capacity = fields.capacity;
    this.#labels = fields.labels;
    this.drainTimeoutMs = fields.drainTimeoutMs;
    this.#descriptorSet = fields.descriptorSet;
    this.#contentHash = fields.contentHash;
  }

  static of(draft: Draft, set: HandlerSet): Registration {
    if (draft.group === undefined) {
      throw new RegistrationError('a responder serves in a group, and none was named');
    }
    const named = groupNameError(draft.group);
    if (named !== undefined) {
      throw new RegistrationError(`\`${draft.group}\` is no group name: ${named}`);
    }
    if (draft.capacity === undefined) {
      throw new RegistrationError('a responder needs a capacity, and none was set');
    }
    let capacity;
    try {
      capacity = capacityOf(draft.capacity);
    } catch (error) {
      throw new RegistrationError(
        `the capacity is no capacity: ${must(error, instanceOf(CapacityError)).message}`,
      );
    }
    if (!Number.isSafeInteger(draft.drainTimeoutMs) || draft.drainTimeoutMs < 0) {
      throw new RegistrationError(
        `the drain timeout is no whole number of milliseconds from zero: ${String(draft.drainTimeoutMs)}`,
      );
    }
    const ops = draft.only === undefined ? set.ops() : narrowed(draft.only, set);
    const [first] = ops;
    if (first === undefined) {
      throw new RegistrationError('`only` names no op');
    }
    const contract = parseOpId(first).contract;
    const other = ops.map((op) => parseOpId(op).contract).find((found) => found !== contract);
    if (other !== undefined) {
      throw new RegistrationError(
        `the ops of one registration belong to two contracts, \`${contract}\` and \`${other}\``,
      );
    }
    let labels;
    try {
      labels = instanceLabels(draft.labels);
    } catch (error) {
      throw new RegistrationError(must(error, instanceOf(InstanceLabelsError)).message);
    }
    return new Registration({
      contract,
      group: draft.group,
      ops,
      capacity,
      labels,
      drainTimeoutMs: draft.drainTimeoutMs,
      descriptorSet: set.descriptorSet,
      contentHash: set.contentHash,
    });
  }

  /** The `Register` frame, which names the registration by `regId` when a resume keeps it. */
  toWire(regId: string | undefined, regRef: string = REG_REF): Register {
    return create(RegisterSchema, {
      regRef,
      regId: regId ?? '',
      group: this.group,
      ops: [...this.ops],
      capacity: this.capacity,
      descriptorSet: this.#descriptorSet,
      descriptorHash: this.#contentHash,
      labels: Object.fromEntries(
        [...this.#labels].sort(([left], [right]) => compareUtf8(left, right)),
      ),
    });
  }
}
