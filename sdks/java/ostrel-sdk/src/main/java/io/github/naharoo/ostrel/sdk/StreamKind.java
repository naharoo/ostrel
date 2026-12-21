package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.ExchangePattern;
import java.util.Optional;

/** The channels a streaming attempt has. */
enum StreamKind {
  REQUEST_STREAM,
  STREAM_REQUEST,
  CHANNEL;

  /**
   * The kind of a pattern the node named, empty for a unary exchange and for a pattern that names
   * none.
   */
  static Optional<StreamKind> of(ExchangePattern pattern) {
    return switch (pattern) {
      case REQUEST_STREAM -> Optional.of(REQUEST_STREAM);
      case STREAM_REQUEST -> Optional.of(STREAM_REQUEST);
      case CHANNEL -> Optional.of(CHANNEL);
      case EXCHANGE_PATTERN_UNSPECIFIED, REQUEST_RESPONSE, UNRECOGNIZED -> Optional.empty();
    };
  }

  /** Whether the caller sends items. */
  boolean hasUp() {
    return this != REQUEST_STREAM;
  }

  /** Whether the responder sends items. */
  boolean hasDown() {
    return this != STREAM_REQUEST;
  }
}
