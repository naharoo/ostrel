import type { Register } from '../wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { attemptKey, type AttemptRef } from './attempt-ref.js';
import { Credits, CreditsError } from './credits.js';
import type { Handler, HandlerSet } from './handlers.js';
import { REG_REF, Registration, RegistrationError, type Draft } from './registration.js';
import { instanceOf, must } from '../must.js';

export type ChargeErrorKind = 'unrequested' | 'unroutable' | 'unknown';

/** Why an invocation cannot be charged to a registration. */
export class ChargeError extends Error {
  override readonly name = 'ChargeError';

  constructor(
    readonly kind: ChargeErrorKind,
    message: string,
    options?: ErrorOptions,
  ) {
    super(message, options);
  }
}

/** What the node has made of a registration in the Session that is open. */
type Binding =
  | { readonly kind: 'unbound' }
  /** The node held it in the last Session and has not said it holds it in this one. */
  | { readonly kind: 'bound'; readonly regId: string }
  | { readonly kind: 'confirmed'; readonly regId: string };

interface Held {
  readonly registration: Registration;
  readonly set: HandlerSet;
  readonly credits: Credits;
  binding: Binding;
}

function regIdOf(binding: Binding): string | undefined {
  return binding.kind === 'unbound' ? undefined : binding.regId;
}

/** The reference a registration is answered by: the first keeps the one a lone registration always had. */
function regRefOf(index: number): string {
  return index === 0 ? REG_REF : `${REG_REF}-${String(index)}`;
}

/** What a registration declared, before it is checked. */
export interface Declaration {
  readonly draft: Draft;
  readonly set: HandlerSet;
}

/**
 * The registrations of a responder, which one Session carries together: what each asks the node for, the credits each
 * has granted, which attempts run for which, and what the node has made of each.
 */
export class Registrations {
  readonly #held: Held[];
  readonly #owners = new Map<string, number>();

  private constructor(held: Held[]) {
    this.#held = held;
  }

  /**
   * The registrations the program declared, refused unless they are one per contract and group. The first at fault
   * is refused, named by its position from one; a contract registered twice in a group names both.
   */
  static of(declared: readonly Declaration[]): Registrations {
    const held: Held[] = [];
    declared.forEach(({ draft, set }, index) => {
      let registration: Registration;
      try {
        registration = Registration.of(draft, set);
      } catch (error) {
        const group = draft.group === undefined ? '' : ` (group \`${draft.group}\`)`;
        throw new RegistrationError(
          `registration ${String(index + 1)}${group}: ${must(error, instanceOf(RegistrationError)).message}`,
        );
      }
      const earlier = held.findIndex(
        (other) =>
          other.registration.contract === registration.contract &&
          other.registration.group === registration.group,
      );
      if (earlier >= 0) {
        throw new RegistrationError(
          `the contract \`${registration.contract}\` is registered twice in the group \`${registration.group}\`, by registrations ${String(earlier + 1)} and ${String(index + 1)}`,
        );
      }
      held.push({
        registration,
        set,
        credits: new Credits(registration.capacity),
        binding: { kind: 'unbound' },
      });
    });
    return new Registrations(held);
  }

  get length(): number {
    return this.#held.length;
  }

  /** The `Register` frames of a node that holds none of them: every registration forgets the id a node gave it. */
  freshRegisters(): Register[] {
    for (const held of this.#held) {
      held.binding = { kind: 'unbound' };
    }
    return this.#registersWhere((binding) => regIdOf(binding) === undefined);
  }

  /** The `Register` frames of the registrations a node that resumed the last Session does not hold. */
  unboundRegisters(): Register[] {
    return this.#registersWhere((binding) => regIdOf(binding) === undefined);
  }

  /** The registrations a node that resumes the last Session re-binds, each named by its id. */
  resumed(): Register[] {
    return this.#registersWhere((binding) => regIdOf(binding) !== undefined);
  }

  #registersWhere(wanted: (binding: Binding) => boolean): Register[] {
    return this.#held.flatMap((held, index) =>
      wanted(held.binding)
        ? [held.registration.toWire(regIdOf(held.binding), regRefOf(index))]
        : [],
    );
  }

  /** The node holds the registration it knows as `regRef` under `regId`; which one that is, if any was asked for. */
  confirm(regRef: string, regId: string): number | undefined {
    const index = this.#indexOf(regRef);
    const held = index === undefined ? undefined : this.#held[index];
    if (held === undefined) {
      return undefined;
    }
    held.binding = { kind: 'confirmed', regId };
    return index;
  }

  #indexOf(regRef: string): number | undefined {
    const index = this.#held.findIndex((_held, at) => regRefOf(at) === regRef);
    return index < 0 ? undefined : index;
  }

  allConfirmed(): boolean {
    return this.#held.every((held) => held.binding.kind === 'confirmed');
  }

  /** A node holds credits per Session: a new one holds none, and has confirmed none of the registrations it is asked to re-bind. */
  newSession(): void {
    for (const held of this.#held) {
      held.credits.newSession();
      if (held.binding.kind === 'confirmed') {
        held.binding = { kind: 'bound', regId: held.binding.regId };
      }
    }
  }

  /**
   * The credits to grant each registration now, given the attempts in flight, which count against the registration
   * that took each of them. Nothing is granted until the node holds every registration, so that the refusal of one is
   * known before any invocation of another is served.
   */
  grants(inFlight: readonly AttemptRef[]): { regId: string; n: number }[] {
    const flying = new Set(inFlight.map(attemptKey));
    for (const key of [...this.#owners.keys()]) {
      if (!flying.has(key)) {
        this.#owners.delete(key);
      }
    }
    if (!this.allConfirmed()) {
      return [];
    }
    return this.#held.flatMap((held, index) => {
      const regId = regIdOf(held.binding);
      const running = inFlight.filter(
        (attempt) => this.#owners.get(attemptKey(attempt)) === index,
      ).length;
      const n = held.credits.nextGrant(running);
      return regId === undefined || n === undefined ? [] : [{ regId, n }];
    });
  }

  /**
   * An invocation used a credit of the registration it names, or of the only registration the responder holds when it
   * names none. A registration the node has not confirmed in this Session holds no credit, so naming one is naming a
   * registration not held. Answers which registration it is.
   */
  charge(regId: string | undefined, attempt: AttemptRef | undefined): number {
    let index: number;
    if (regId === undefined) {
      if (this.#held.length !== 1) {
        throw new ChargeError(
          'unroutable',
          'the invocation names no registration, and the responder holds several',
        );
      }
      index = 0;
    } else {
      index = this.#held.findIndex(
        (held) => held.binding.kind === 'confirmed' && held.binding.regId === regId,
      );
      if (index < 0) {
        throw new ChargeError(
          'unknown',
          `the invocation names \`${regId}\`, which this responder does not hold`,
        );
      }
    }
    try {
      this.#held[index]?.credits.invoked();
    } catch (error) {
      throw new ChargeError('unrequested', must(error, instanceOf(CreditsError)).message, {
        cause: error,
      });
    }
    if (attempt !== undefined) {
      this.#owners.set(attemptKey(attempt), index);
    }
    return index;
  }

  /** The handler of `op` in the registration at `index`, if that registration serves it. */
  handler(index: number, op: string): Handler | undefined {
    const held = this.#held[index];
    return held?.registration.ops.includes(op) === true ? held.set.handler(op) : undefined;
  }

  holds(regId: string): boolean {
    return this.#held.some((held) => regIdOf(held.binding) === regId);
  }

  /** The ids the node gave the registrations it holds, in declaration order. */
  regIds(): string[] {
    return this.#held.flatMap((held) => regIdOf(held.binding) ?? []);
  }

  /** When each registration stops waiting for its handlers, once a drain was asked for at `askedMs`. */
  drainDeadlines(askedMs: number): { index: number; dueMs: number }[] {
    return this.#held.map((held, index) => ({
      index,
      dueMs: askedMs + held.registration.drainTimeoutMs,
    }));
  }

  /** How long a responder that shuts down waits at most, which is what the registration that waits longest does. */
  longestDrainTimeoutMs(): number {
    return Math.max(0, ...this.#held.map((held) => held.registration.drainTimeoutMs));
  }

  /** The contract and group of the registration the node knows as `regRef`. */
  refused(regRef: string): { contract: string; group: string } | undefined {
    const index = this.#indexOf(regRef);
    const held = index === undefined ? undefined : this.#held[index];
    return held === undefined
      ? undefined
      : { contract: held.registration.contract, group: held.registration.group };
  }

  /** Whether the attempt is one of those taken for a registration among `indices`. */
  ownedBy(indices: readonly number[], attempt: AttemptRef): boolean {
    const owner = this.#owners.get(attemptKey(attempt));
    return owner !== undefined && indices.includes(owner);
  }

  /** The group of the registration at `index`, which is empty where there is none. */
  group(index: number): string {
    return this.#held[index]?.registration.group ?? '';
  }

  /** The ids of the registrations the node confirmed in the Session that is open. */
  confirmedIds(): string[] {
    return this.#held.flatMap((held) =>
      held.binding.kind === 'confirmed' ? [held.binding.regId] : [],
    );
  }
}
