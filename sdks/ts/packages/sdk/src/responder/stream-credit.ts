/** What a sender may still write on a channel of a streaming call: the items and bytes granted and not yet used. */
export class Credit {
  #items: number;
  #bytes: number;

  constructor(items: number, bytes: number) {
    this.#items = items;
    this.#bytes = bytes;
  }

  /** Adds what the node granted. */
  add(items: number, bytes: number): void {
    this.#items += items;
    this.#bytes += bytes;
  }

  /** Uses one item of `length` bytes if the credit covers both, and leaves the credit as it was if not. */
  tryTake(length: number): boolean {
    if (this.#items === 0 || this.#bytes < length) {
      return false;
    }
    this.#items -= 1;
    this.#bytes -= length;
    return true;
  }
}
