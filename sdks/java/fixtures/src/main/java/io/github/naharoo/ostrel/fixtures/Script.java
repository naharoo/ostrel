package io.github.naharoo.ostrel.fixtures;

import java.time.Duration;
import java.util.List;

/** What the matrix sends and what it expects back, which is the same table in every language. */
final class Script {
  static final String ORDER_ID = "matrix-1";
  static final String SKU = "matrix-sku";
  static final int QUANTITY = 1;
  static final int WATCHED_ITEMS = 3;
  static final int SENT_ITEMS = 3;
  static final List<String> CHATTED = List.of("a", "b");
  static final int ANNOUNCED = 7;

  static final String REQUEST_RESPONSE = "request-response";
  static final String REQUEST_STREAM = "request-stream";
  static final String STREAM_REQUEST = "stream-request";
  static final String CHANNEL = "channel";
  static final String BROADCAST = "broadcast";

  static final List<String> EXCHANGES =
      List.of(REQUEST_RESPONSE, REQUEST_STREAM, STREAM_REQUEST, CHANNEL, BROADCAST);

  static final String READY = "ready";
  static final String NOT_READY_PREFIX = "not ready: ";
  static final String FAILED_PREFIX = "failed: ";
  static final String END = "end";

  /** How long the responder drains for when it is told to stop. */
  static final Duration DRAIN_TIMEOUT = Duration.ofSeconds(3);

  /** How many attempts a registration of the matrix takes at once. */
  static final int CAPACITY = 4;

  /**
   * The timeout of every call, past the matrix's own bound: a cell fails by its transcript, never
   * by a bound of the fixture's own.
   */
  static final Duration CALL_TIMEOUT = Duration.ofMinutes(10);

  private Script() {}
}
