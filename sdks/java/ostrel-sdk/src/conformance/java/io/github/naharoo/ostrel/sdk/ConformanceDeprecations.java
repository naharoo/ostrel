package io.github.naharoo.ostrel.sdk;

import java.util.concurrent.atomic.AtomicLong;
import java.util.logging.Handler;
import java.util.logging.Level;
import java.util.logging.LogRecord;
import java.util.logging.Logger;

/**
 * Counts the records of the SDK's own loggers at warning level or above whose message says {@code
 * deprecated}: what the SDK logs when the node serves its release as deprecated.
 */
final class ConformanceDeprecations extends Handler {
  private final AtomicLong count = new AtomicLong();

  /**
   * The logger the SDK logs through; held, because a logger nobody refers to is collected with its
   * handlers.
   */
  private static final Logger SDK = Logger.getLogger("io.github.naharoo.ostrel");

  static ConformanceDeprecations installed() {
    ConformanceDeprecations handler = new ConformanceDeprecations();
    SDK.addHandler(handler);
    return handler;
  }

  long count() {
    return count.get();
  }

  @Override
  public void publish(LogRecord record) {
    String message = record.getMessage();
    if (record.getLevel().intValue() >= Level.WARNING.intValue()
        && message != null
        && message.contains("deprecated")) {
      count.incrementAndGet();
    }
  }

  @Override
  public void flush() {}

  @Override
  public void close() {}
}
