package io.github.naharoo.ostrel.sdk;

import java.util.concurrent.atomic.AtomicLong;
import java.util.logging.Handler;
import java.util.logging.Level;
import java.util.logging.LogRecord;
import java.util.logging.Logger;

/**
 * Counts the records at warning level or above whose message says {@code deprecated}: what the SDK
 * logs when the node serves its release as deprecated.
 */
final class ConformanceDeprecations extends Handler {
  private final AtomicLong count = new AtomicLong();

  static ConformanceDeprecations installed() {
    ConformanceDeprecations handler = new ConformanceDeprecations();
    Logger.getLogger("").addHandler(handler);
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
