package io.github.naharoo.ostrel.sdk;

/** Whether the op's handler ran, which decides whether a caller may repeat the call. */
public enum Executed {
  /** The gateway said nothing. */
  UNSPECIFIED,
  /** The handler did not run. */
  NO,
  /** The handler ran. */
  YES,
  /** Whether the handler ran is not known. */
  UNKNOWN;

  static Executed fromWire(int number) {
    return switch (number) {
      case 1 -> NO;
      case 2 -> YES;
      case 3 -> UNKNOWN;
      default -> UNSPECIFIED;
    };
  }
}
