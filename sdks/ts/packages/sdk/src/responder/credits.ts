const MAX_CAPACITY = 4_294_967_295;

/** Why a capacity is none. */
export class CapacityError extends Error {
  override readonly name = 'CapacityError';
}

/** The node sent an invocation the responder granted no credit for. */
export class CreditsError extends Error {
  override readonly name = 'CreditsError';

  constructor() {
    super('the node sent an invocation the responder granted no credit for');
  }
}

/** How many invocations a registration holds at once, which is at least one and fits the wire's 32 bits. */
export function capacityOf(capacity: number): number {
  if (capacity === 0) {
    throw new CapacityError('a capacity of zero serves no invocation');
  }
  if (!Number.isInteger(capacity) || capacity < 0 || capacity > MAX_CAPACITY) {
    throw new CapacityError(
      `a capacity is a whole number of invocations from 1 to ${String(MAX_CAPACITY)}, not ${String(capacity)}`,
    );
  }
  return capacity;
}

/**
 * The credits a node holds for one registration, as far as the responder can know them. A credit is a promise to
 * take one invocation, so only what the capacity leaves free is granted: the credits the node still holds and the
 * attempts in flight together never exceed it.
 */
export class Credits {
  readonly #capacity: number;
  #heldByTheNode = 0;

  constructor(capacity: number) {
    this.#capacity = capacity;
  }

  /** The credits to grant now, given the attempts in flight; they count as held by the node from here on. */
  nextGrant(inFlight: number): number | undefined {
    const free = Math.max(0, this.#capacity - inFlight - this.#heldByTheNode);
    if (free === 0) {
      return undefined;
    }
    this.#heldByTheNode += free;
    return free;
  }

  /** The node claimed an invocation, which uses one of its credits. */
  invoked(): void {
    if (this.#heldByTheNode === 0) {
      throw new CreditsError();
    }
    this.#heldByTheNode -= 1;
  }

  /** Credits are kept per node, so a node that takes over the registration holds none until it is granted some. */
  newSession(): void {
    this.#heldByTheNode = 0;
  }
}
