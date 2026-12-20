package io.github.naharoo.ostrel.sdk;

import java.util.List;
import java.util.Map;

/** The JSON lines of the driver: any map, list, text, number, flag or null as one line. */
final class Lines {
  private Lines() {}

  static String render(Object value) {
    StringBuilder out = new StringBuilder();
    write(out, value);
    return out.toString();
  }

  private static void write(StringBuilder out, Object value) {
    switch (value) {
      case null -> out.append("null");
      case String text -> out.append(Json.quote(text));
      case Map<?, ?> object -> {
        out.append('{');
        boolean first = true;
        for (Map.Entry<?, ?> member : object.entrySet()) {
          if (!first) {
            out.append(',');
          }
          first = false;
          out.append(Json.quote(String.valueOf(member.getKey()))).append(':');
          write(out, member.getValue());
        }
        out.append('}');
      }
      case List<?> array -> {
        out.append('[');
        boolean first = true;
        for (Object item : array) {
          if (!first) {
            out.append(',');
          }
          first = false;
          write(out, item);
        }
        out.append(']');
      }
      default -> out.append(value);
    }
  }
}
