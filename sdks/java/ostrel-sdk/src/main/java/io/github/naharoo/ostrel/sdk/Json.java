package io.github.naharoo.ostrel.sdk;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * A strict JSON reader and writer for the two documents the runtime reads or writes itself: a JWK
 * and a token response. Objects are {@link Map}s, arrays {@link List}s, integers {@link Long}s and
 * other numbers {@link Double}s.
 */
final class Json {
  private final String text;
  private int position;

  private Json(String text) {
    this.text = text;
  }

  /** The value {@code text} holds. */
  static Object parse(String text) {
    Json reader = new Json(text);
    Object value = reader.value();
    reader.skipWhitespace();
    if (reader.position < text.length()) {
      throw new JsonException("unexpected text after the value at offset " + reader.position);
    }
    return value;
  }

  /** The object {@code text} holds. */
  @SuppressWarnings("unchecked")
  static Map<String, Object> parseObject(String text) {
    if (parse(text) instanceof Map<?, ?> object) {
      return (Map<String, Object>) object;
    }
    throw new JsonException("the text is not a JSON object");
  }

  /** {@code text} as a JSON string literal. */
  static String quote(String text) {
    StringBuilder quoted = new StringBuilder("\"");
    for (int index = 0; index < text.length(); index++) {
      char character = text.charAt(index);
      switch (character) {
        case '"' -> quoted.append("\\\"");
        case '\\' -> quoted.append("\\\\");
        case '\n' -> quoted.append("\\n");
        case '\r' -> quoted.append("\\r");
        case '\t' -> quoted.append("\\t");
        case '\b' -> quoted.append("\\b");
        case '\f' -> quoted.append("\\f");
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

  /**
   * The object of strings and integers {@code members} holds, its members in the order of the map.
   */
  static String write(Map<String, ?> members) {
    StringBuilder object = new StringBuilder("{");
    boolean first = true;
    for (Map.Entry<String, ?> member : members.entrySet()) {
      if (!first) {
        object.append(',');
      }
      first = false;
      object.append(quote(member.getKey())).append(':');
      Object value = member.getValue();
      object.append(value instanceof String string ? quote(string) : String.valueOf(value));
    }
    return object.append('}').toString();
  }

  private Object value() {
    skipWhitespace();
    if (position >= text.length()) {
      throw new JsonException("the text ends inside a value at offset " + position);
    }
    char next = text.charAt(position);
    return switch (next) {
      case '{' -> object();
      case '[' -> array();
      case '"' -> string();
      case 't' -> literal("true", true);
      case 'f' -> literal("false", false);
      case 'n' -> literal("null", null);
      default -> {
        if (next == '-' || Character.isDigit(next)) {
          yield number();
        }
        throw unexpected();
      }
    };
  }

  private Object literal(String word, Object value) {
    if (!text.startsWith(word, position)) {
      throw unexpected();
    }
    position += word.length();
    return value;
  }

  private Map<String, Object> object() {
    Map<String, Object> members = new LinkedHashMap<>();
    position++;
    skipWhitespace();
    if (peek() == '}') {
      position++;
      return members;
    }
    while (true) {
      skipWhitespace();
      if (peek() != '"') {
        throw unexpectedOrEnd();
      }
      String name = string();
      skipWhitespace();
      expect(':');
      members.put(name, value());
      skipWhitespace();
      if (peek() == ',') {
        position++;
      } else if (peek() == '}') {
        position++;
        return members;
      } else {
        throw unexpectedOrEnd();
      }
    }
  }

  private List<Object> array() {
    List<Object> items = new ArrayList<>();
    position++;
    skipWhitespace();
    if (peek() == ']') {
      position++;
      return items;
    }
    while (true) {
      items.add(value());
      skipWhitespace();
      if (peek() == ',') {
        position++;
      } else if (peek() == ']') {
        position++;
        return items;
      } else {
        throw unexpectedOrEnd();
      }
    }
  }

  private String string() {
    position++;
    StringBuilder decoded = new StringBuilder();
    while (position < text.length()) {
      char character = text.charAt(position);
      if (character == '"') {
        position++;
        return decoded.toString();
      }
      if (character < 0x20) {
        throw new JsonException("a string holds a raw control character at offset " + position);
      }
      if (character == '\\') {
        position++;
        decoded.append(escape());
      } else {
        decoded.append(character);
        position++;
      }
    }
    throw new JsonException("the text ends inside a string at offset " + position);
  }

  private char escape() {
    if (position >= text.length()) {
      throw new JsonException("the text ends inside a string at offset " + position);
    }
    char code = text.charAt(position);
    char decoded =
        switch (code) {
          case '"', '\\', '/' -> code;
          case 'n' -> '\n';
          case 'r' -> '\r';
          case 't' -> '\t';
          case 'b' -> '\b';
          case 'f' -> '\f';
          case 'u' -> unicode();
          default ->
              throw new JsonException("unknown escape '\\" + code + "' at offset " + position);
        };
    position++;
    return decoded;
  }

  private char unicode() {
    if (position + 4 >= text.length()) {
      throw new JsonException("the text ends inside a string at offset " + text.length());
    }
    try {
      char decoded = (char) Integer.parseInt(text.substring(position + 1, position + 5), 16);
      position += 4;
      return decoded;
    } catch (NumberFormatException notHex) {
      throw new JsonException("a unicode escape is no hexadecimal at offset " + position);
    }
  }

  private Object number() {
    int start = position;
    if (peek() == '-') {
      position++;
    }
    boolean integral = true;
    while (position < text.length()) {
      char character = text.charAt(position);
      if (Character.isDigit(character)) {
        position++;
      } else if (character == '.'
          || character == 'e'
          || character == 'E'
          || character == '+'
          || character == '-') {
        integral = false;
        position++;
      } else {
        break;
      }
    }
    String digits = text.substring(start, position);
    try {
      return integral ? (Object) Long.parseLong(digits) : (Object) Double.parseDouble(digits);
    } catch (NumberFormatException notANumber) {
      if (integral
          && digits.chars().allMatch(c -> c == '-' || Character.isDigit(c))
          && digits.length() > 1) {
        throw new JsonException("the number " + digits + " does not fit a 64-bit integer");
      }
      throw new JsonException("the text holds no number at offset " + start);
    }
  }

  private void expect(char expected) {
    if (peek() != expected) {
      throw new JsonException("expected '" + expected + "' at offset " + position);
    }
    position++;
  }

  private int peek() {
    return position < text.length() ? text.charAt(position) : -1;
  }

  private JsonException unexpected() {
    return new JsonException(
        "unexpected character '" + text.charAt(position) + "' at offset " + position);
  }

  private JsonException unexpectedOrEnd() {
    return position >= text.length()
        ? new JsonException("the text ends inside a value at offset " + position)
        : unexpected();
  }

  private void skipWhitespace() {
    while (position < text.length() && " \t\n\r".indexOf(text.charAt(position)) >= 0) {
      position++;
    }
  }
}
