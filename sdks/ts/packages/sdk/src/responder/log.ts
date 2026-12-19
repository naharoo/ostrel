export type LogLevel = 'debug' | 'info' | 'warn' | 'error';

/** Where a responder writes what it has to say about itself and the handlers it runs. */
export interface Log {
  write(level: LogLevel, message: string): void;
}

/** Warnings and errors go to the console of the process; what is only of interest to a debugger is dropped. */
export const consoleLog: Log = {
  write(level, message) {
    if (level === 'warn') {
      console.warn(`ostrel: ${message}`);
    } else if (level === 'error') {
      console.error(`ostrel: ${message}`);
    }
  },
};
