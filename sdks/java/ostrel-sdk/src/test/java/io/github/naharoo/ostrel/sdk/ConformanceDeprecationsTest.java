package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;

import java.util.logging.Level;
import java.util.logging.LogRecord;
import org.junit.jupiter.api.Test;

class ConformanceDeprecationsTest {
  private static LogRecord record(Level level, String message) {
    return new LogRecord(level, message);
  }

  @Test
  void aWarningThatSaysDeprecatedIsCounted() {
    ConformanceDeprecations handler = new ConformanceDeprecations();
    handler.publish(record(Level.WARNING, "the node serves this sdk release only as deprecated"));
    handler.publish(record(Level.SEVERE, "deprecated"));
    assertEquals(2, handler.count());
  }

  @Test
  void aWarningThatDoesNotSayDeprecatedIsNotCounted() {
    ConformanceDeprecations handler = new ConformanceDeprecations();
    handler.publish(record(Level.WARNING, "the session could not be re-authenticated"));
    assertEquals(0, handler.count());
  }

  @Test
  void whatIsBelowWarningIsNotCounted() {
    ConformanceDeprecations handler = new ConformanceDeprecations();
    handler.publish(record(Level.INFO, "deprecated"));
    handler.publish(record(Level.FINE, "deprecated"));
    assertEquals(0, handler.count());
  }

  @Test
  void aRecordWithoutAMessageIsNotCounted() {
    ConformanceDeprecations handler = new ConformanceDeprecations();
    handler.publish(record(Level.WARNING, null));
    assertEquals(0, handler.count());
  }

  @Test
  void aWarningOfAnotherLoggerThatSaysDeprecatedIsNotCounted() {
    ConformanceDeprecations handler = ConformanceDeprecations.installed();
    java.util.logging.Logger.getLogger("io.grpc.netty").warning("a setting is deprecated");
    assertEquals(0, handler.count());
  }

  @Test
  void aWarningTheSdkLogsThroughSystemLoggerReachesTheInstalledHandler() {
    ConformanceDeprecations handler = ConformanceDeprecations.installed();
    System.getLogger("io.github.naharoo.ostrel.sdk.Engine")
        .log(System.Logger.Level.WARNING, "the node serves this sdk release only as deprecated");
    assertEquals(1, handler.count());
  }
}
