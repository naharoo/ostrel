package io.github.naharoo.ostrel.sdk;

import java.io.IOException;
import java.io.InputStream;
import java.io.UncheckedIOException;
import java.util.Properties;

/** The version of this runtime, and the check that generated code was built for it. */
// The generated stubs import this class by this name.
@SuppressWarnings("AvoidCommonTypeNames")
public final class Runtime {
  private static final String VERSION = loadVersion();

  private Runtime() {}

  /**
   * The version of this runtime.
   *
   * @return the version
   */
  public static String version() {
    return VERSION;
  }

  /**
   * Refuses generated code that was built for another version of this runtime.
   *
   * @param range the caret range the generated code declares, such as {@code ^0.1.0}
   * @throws IncompatibleRuntimeException if the range is no caret range or does not admit this
   *     runtime
   */
  public static void require(String range) {
    switch (RuntimeRange.admission(range, VERSION)) {
      case ADMITTED -> {}
      case OUTSIDE ->
          throw new IncompatibleRuntimeException(
              "the generated code needs another version of ostrel-sdk than the one linked: it requires "
                  + range
                  + " and "
                  + VERSION
                  + " is linked");
      case MALFORMED_RANGE ->
          throw new IncompatibleRuntimeException(
              "the generated code declares no runtime range of the form ^MAJOR.MINOR.PATCH[-PRE]: `"
                  + range
                  + "`");
      case MALFORMED_RUNTIME ->
          throw new IncompatibleRuntimeException("the linked ostrel-sdk has no version");
    }
  }

  private static String loadVersion() {
    try (InputStream stream = Runtime.class.getResourceAsStream("sdk.properties")) {
      if (stream == null) {
        throw new IllegalStateException("the ostrel-sdk jar carries no sdk.properties");
      }
      Properties properties = new Properties();
      properties.load(stream);
      return properties.getProperty("version", "");
    } catch (IOException unreadable) {
      throw new UncheckedIOException(unreadable);
    }
  }
}
