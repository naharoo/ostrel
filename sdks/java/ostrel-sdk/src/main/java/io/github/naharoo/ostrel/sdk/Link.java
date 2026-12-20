package io.github.naharoo.ostrel.sdk;

/** Which connection an {@code Invoke} is written on. */
enum Link {
  /** The connection every rpc of the client shares. */
  SHARED,
  /**
   * A connection made for this request alone, so that it is not the one that refused an earlier
   * one.
   */
  FRESH
}
