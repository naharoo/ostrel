/** Wakes one waiter, and remembers a wake nobody was waiting for, so that it is never lost. */
export class Notify {
  #permit = false;
  #waiter: (() => void) | undefined;
  #linked: Notify | undefined;

  /** Passes every wake on to `other` as well, which keeps its own permit. */
  link(other: Notify): void {
    this.#linked = other;
  }

  /** Forgets the wait that is open, which was given up, so that the next wake is kept for the next wait. */
  cancelWait(): void {
    this.#waiter = undefined;
  }

  notify(): void {
    this.#linked?.notify();
    const waiter = this.#waiter;
    if (waiter === undefined) {
      this.#permit = true;
      return;
    }
    this.#waiter = undefined;
    waiter();
  }

  /** Completes at once if a wake was left, and otherwise when the next one comes. Only one wait is open at a time. */
  wait(): Promise<void> {
    if (this.#permit) {
      this.#permit = false;
      return Promise.resolve();
    }
    return new Promise((resolve) => {
      this.#waiter = resolve;
    });
  }
}
