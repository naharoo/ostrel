package probe;

import java.io.IOException;
import java.lang.instrument.ClassFileTransformer;
import java.lang.instrument.Instrumentation;
import java.net.URISyntaxException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.CodeSource;
import java.security.ProtectionDomain;
import java.util.Map;
import java.util.Set;
import java.util.TreeMap;
import java.util.TreeSet;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Loaded into every run of a Java consumer (`java -javaagent:probe.jar ...`): when the JVM ends it writes down, from
 * inside the process, where every class it loaded came from and what the process was configured with. What Gradle
 * resolved is not what the JVM loaded, so the check reads this, and it reads it for every command the consumer ran.
 *
 * <p>A class of ostrel or of the consumer is recorded when a loader defines it, by a transformer that sees every
 * definition after the agent starts, whatever loader made it and whether or not the loader is still alive when the JVM
 * ends; every place a name was defined from is kept, and a class defined with no code source is recorded at {@value #NONE}, which the check refuses, and a definition
 * that carries no name at all and no code source is recorded as unnamed. What the JVM defined before the agent
 * started is the JDK's own and is not claimed.
 *
 * <p>OSTREL_PROBE_DIR names the directory of the reports: one `<pid>.json` for each process.
 */
public final class Probe {
  private static final String[] ENVIRONMENT = {
    "CLASSPATH", "JAVA_TOOL_OPTIONS", "_JAVA_OPTIONS", "JDK_JAVA_OPTIONS", "GRADLE_OPTS"
  };

  static final String NONE = "<none>";

  private static final Map<String, Set<String>> DEFINED = new ConcurrentHashMap<>();
  private static final Set<String> UNNAMED = ConcurrentHashMap.newKeySet();

  private Probe() {}

  public static void premain(String arguments, Instrumentation instrumentation) {
    String directory = System.getenv("OSTREL_PROBE_DIR");
    if (directory == null) {
      throw new IllegalStateException("OSTREL_PROBE_DIR names no directory for the reports");
    }
    Path report = Path.of(directory, ProcessHandle.current().pid() + ".json");
    instrumentation.addTransformer(new Definitions());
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
    Map<String, Set<String>> classes = new TreeMap<>();
    TreeSet<String> locations = new TreeSet<>();
    DEFINED.forEach((name, found) -> classes.computeIfAbsent(name, key -> new TreeSet<>()).addAll(found));
    for (Class<?> loaded : instrumentation.getAllLoadedClasses()) {
      if (loaded.getName().startsWith("probe.")) {
        continue;
      }
      String location = location(loaded.getProtectionDomain());
      if (!NONE.equals(location)) {
        locations.add(location);
      }
      if (watched(loaded.getName())) {
        classes.computeIfAbsent(loaded.getName(), key -> new TreeSet<>()).add(location);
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
    for (Map.Entry<String, Set<String>> entry : classes.entrySet()) {
      json.append(first ? "" : ",").append(quote(entry.getKey())).append(":[");
      boolean firstLocation = true;
      for (String location : entry.getValue()) {
        json.append(firstLocation ? "" : ",").append(quote(location));
        firstLocation = false;
      }
      json.append(']');
      first = false;
    }
    json.append("},\"unnamed\":[");
    first = true;
    for (String location : new TreeSet<>(UNNAMED)) {
      json.append(first ? "" : ",").append(quote(location));
      first = false;
    }
    return json.append("]}").toString();
  }

  private static boolean watched(String name) {
    return name.startsWith("io.github.naharoo.ostrel") || name.startsWith("consumer.");
  }

  /** The real path of where a class's code came from, or {@value #NONE} where it came from nowhere. */
  private static String location(ProtectionDomain domain) {
    CodeSource source = domain == null ? null : domain.getCodeSource();
    if (source == null || source.getLocation() == null) {
      return NONE;
    }
    try {
      return real(source.getLocation());
    } catch (IOException | URISyntaxException unreadable) {
      return source.getLocation().toString();
    }
  }

  private static final class Definitions implements ClassFileTransformer {
    @Override
    public byte[] transform(
        ClassLoader loader, String name, Class<?> redefined, ProtectionDomain domain, byte[] bytes) {
      String location = location(domain);
      if (name == null) {
        if (NONE.equals(location)) {
          UNNAMED.add(location);
        }
      } else if (watched(name.replace('/', '.'))) {
        DEFINED.computeIfAbsent(name.replace('/', '.'), key -> ConcurrentHashMap.newKeySet()).add(location);
      }
      return null;
    }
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
