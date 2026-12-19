/** Wakes one waiter, and remembers a wake nobody was waiting for, so that it is never lost. */
export class Notify {
  #permit = false;
  #waiter: (() => void) | undefined;

  notify(): void {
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
