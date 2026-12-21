import type { Log, LogLevel } from '../responder/log.js';

export interface LogEntry {
  readonly level: LogLevel;
  readonly message: string;
}

/** A log that keeps what it was told, for a test to read. */
export interface RecordingLog extends Log {
  readonly entries: LogEntry[];
}

export function recordingLog(): RecordingLog {
  const entries: LogEntry[] = [];
  return {
    entries,
    write(level, message) {
      entries.push({ level, message });
    },
  };
}
