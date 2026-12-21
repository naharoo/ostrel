import { create } from '@bufbuild/protobuf';
import { DurationSchema, type Duration } from '@bufbuild/protobuf/wkt';

const NANOS_PER_MS = 1_000_000;
const NANOS_PER_SECOND = 1_000_000_000;

/** The protobuf duration of `ms` milliseconds, to the nanosecond. */
export function durationOfMs(ms: number): Duration {
  const whole = Math.floor(ms / 1000);
  const nanos = Math.round((ms - whole * 1000) * NANOS_PER_MS);
  return nanos >= NANOS_PER_SECOND
    ? create(DurationSchema, { seconds: BigInt(whole + 1), nanos: 0 })
    : create(DurationSchema, { seconds: BigInt(whole), nanos });
}

/** The milliseconds of a protobuf duration, if there is one. */
export function msOfDuration(duration: Duration | undefined): number | undefined {
  return duration === undefined
    ? undefined
    : Number(duration.seconds) * 1000 + duration.nanos / NANOS_PER_MS;
}
