package probe;

import java.io.IOException;
import java.lang.instrument.Instrumentation;
import java.net.URISyntaxException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.CodeSource;
import java.util.Map;
import java.util.TreeMap;
import java.util.TreeSet;

/**
 * Loaded into every run of a Java consumer (`java -javaagent:probe.jar ...`): when the JVM ends it writes down, from
 * inside the process, where every class it loaded came from and what the process was configured with. What Gradle
 * resolved is not what the JVM loaded, so the check reads this, and it reads it for every command the consumer ran.
 *
 * <p>OSTREL_PROBE_DIR names the directory of the reports: one `<pid>.json` for each process.
 */
public final class Probe {
  private static final String[] ENVIRONMENT = {
    "CLASSPATH", "JAVA_TOOL_OPTIONS", "_JAVA_OPTIONS", "JDK_JAVA_OPTIONS", "GRADLE_OPTS"
  };

  private Probe() {}

  public static void premain(String arguments, Instrumentation instrumentation) {
    String directory = System.getenv("OSTREL_PROBE_DIR");
    if (directory == null) {
      throw new IllegalStateException("OSTREL_PROBE_DIR names no directory for the reports");
    }
    Path report = Path.of(directory, ProcessHandle.current().pid() + ".json");
    Runtime.getRuntime()
        .addShutdownHook(
            new Thread(
                () -> {
                  try {
                    Files.writeString(report, report(instrumentation), StandardCharsets.UTF_8);
                  } catch (IOException | URISyntaxException failed) {
                    System.err.println("probe: " + failed);
                  }
                }));
  }

  private static String report(Instrumentation instrumentation) throws IOException, URISyntaxException {
    Map<String, String> classes = new TreeMap<>();
    TreeSet<String> locations = new TreeSet<>();
    for (Class<?> loaded : instrumentation.getAllLoadedClasses()) {
      CodeSource source = loaded.getProtectionDomain() == null ? null : loaded.getProtectionDomain().getCodeSource();
      if (source == null || source.getLocation() == null || loaded.getName().startsWith("probe.")) {
        continue;
      }
      String location = real(source.getLocation());
      locations.add(location);
      if (loaded.getName().startsWith("io.github.naharoo.ostrel") || loaded.getName().startsWith("consumer.")) {
        classes.put(loaded.getName(), location);
      }
    }
    StringBuilder json = new StringBuilder("{");
    json.append("\"command\":").append(quote(command())).append(',');
    json.append("\"class_path\":").append(quote(System.getProperty("java.class.path", ""))).append(',');
    json.append("\"module_path\":").append(quote(System.getProperty("jdk.module.path", ""))).append(',');
    json.append("\"jnu_encoding\":").append(quote(System.getProperty("sun.jnu.encoding", ""))).append(',');
    json.append("\"environment\":{");
    for (int at = 0; at < ENVIRONMENT.length; at++) {
      String value = System.getenv(ENVIRONMENT[at]);
      json.append(at == 0 ? "" : ",").append(quote(ENVIRONMENT[at])).append(':').append(value == null ? "null" : quote(value));
    }
    json.append("},\"locations\":[");
    boolean first = true;
    for (String location : locations) {
      json.append(first ? "" : ",").append(quote(location));
      first = false;
    }
    json.append("],\"classes\":{");
    first = true;
    for (Map.Entry<String, String> entry : classes.entrySet()) {
      json.append(first ? "" : ",").append(quote(entry.getKey())).append(':').append(quote(entry.getValue()));
      first = false;
    }
    return json.append("}}").toString();
  }

  /** The first word of the command line the JVM was started for after the main class: describe, respond or call. */
  private static String command() {
    String[] words = System.getProperty("sun.java.command", "").split(" ");
    return words.length > 1 ? words[1] : "";
  }

  private static String real(java.net.URL location) throws IOException, URISyntaxException {
    if (!"file".equals(location.getProtocol())) {
      return location.toString();
    }
    return Path.of(location.toURI()).toRealPath().toString();
  }

  private static String quote(String text) {
    StringBuilder quoted = new StringBuilder("\"");
    for (char character : text.toCharArray()) {
      switch (character) {
        case '"' -> quoted.append("\\\"");
        case '\\' -> quoted.append("\\\\");
        case '\n' -> quoted.append("\\n");
        default -> {
          if (character < 0x20) {
            quoted.append(String.format("\\u%04x", (int) character));
          } else {
            quoted.append(character);
          }
        }
      }
    }
    return quoted.append('"').toString();
  }
}
