import type { Log } from '@naharoo/ostrel-sdk';

/**
 * Writes what a responder says to standard error, where the runner reads it and repeats it in the message of a
 * step that waited in vain (standard output carries the protocol and nothing else), and counts the warnings and
 * errors whose message says `deprecated`: what the SDK logs when the node serves its release as deprecated.
 */
export class DeprecationWarnings implements Log {
  #count = 0;

  get count(): number {
    return this.#count;
  }

  write(...[level, message]: Parameters<Log['write']>): void {
    process.stderr.write(`${level}: ${message}\n`);
    if ((level === 'warn' || level === 'error') && message.includes('deprecated')) {
      this.#count += 1;
    }
  }
}
