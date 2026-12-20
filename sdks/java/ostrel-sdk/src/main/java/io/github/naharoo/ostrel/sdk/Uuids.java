package io.github.naharoo.ostrel.sdk;

import java.security.SecureRandom;
import java.util.UUID;

/** The identifiers a call makes for itself. */
final class Uuids {
  private static final SecureRandom RANDOM = new SecureRandom();

  private Uuids() {}

  /** A random (version 4) UUID, which a generated idempotency key is. */
  static String random() {
    return UUID.randomUUID().toString();
  }

  /**
   * A time-ordered (version 7) UUID, which the logs of every party name one logical call by.
   *
   * @param epochMilli the milliseconds since the epoch the identifier is made at
   */
  static String timeOrdered(long epochMilli) {
    byte[] random = new byte[10];
    RANDOM.nextBytes(random);
    long high = (epochMilli << 16) | 0x7000L | ((random[0] & 0x0fL) << 8) | (random[1] & 0xffL);
    long low = 0x8000_0000_0000_0000L | ((random[2] & 0x3fL) << 56);
    for (int index = 3; index < 10; index++) {
      low |= (random[index] & 0xffL) << (8 * (9 - index));
    }
    return new UUID(high, low).toString();
  }
}
