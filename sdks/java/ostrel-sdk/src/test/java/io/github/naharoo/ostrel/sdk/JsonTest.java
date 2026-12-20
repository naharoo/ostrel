package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;

import java.util.List;
import java.util.Map;
import org.junit.jupiter.api.Test;

class JsonTest {
  @Test
  void anObjectKeepsItsMembersWithTheirTypes() {
    Object parsed =
        Json.parse(
            "{\"a\": \"text\", \"b\": 42, \"c\": true, \"d\": null, \"e\": [1, \"x\"], \"f\": {\"g\": -7}}");

    assertEquals(
        Map.of("a", "text", "b", 42L, "c", true, "e", List.of(1L, "x"), "f", Map.of("g", -7L)),
        withoutNulls(parsed));
  }

  @Test
  void aNullMemberIsKeptAsNull() {
    Map<String, Object> parsed = Json.parseObject("{\"d\": null}");

    assertEquals(true, parsed.containsKey("d"));
    assertEquals(null, parsed.get("d"));
  }

  @Test
  void anEscapedStringIsDecoded() {
    assertEquals(
        "line\n\"quoted\" \\ é \u00e9 /",
        Json.parseObject("{\"s\": \"line\\n\\\"quoted\\\" \\\\ é \\u00e9 \\/\"}").get("s"));
  }

  @Test
  void aNumberWithAFractionOrExponentIsADouble() {
    Map<String, Object> parsed = Json.parseObject("{\"a\": 1.5, \"b\": 2e3}");

    assertEquals(1.5, parsed.get("a"));
    assertEquals(2000.0, parsed.get("b"));
  }

  @Test
  void anIntegerBeyondALongIsRefused() {
    JsonException refused =
        assertThrows(JsonException.class, () -> Json.parse("99999999999999999999"));

    assertEquals(
        "the number 99999999999999999999 does not fit a 64-bit integer", refused.getMessage());
  }

  @Test
  void textAfterTheValueIsRefused() {
    JsonException refused = assertThrows(JsonException.class, () -> Json.parse("{} {}"));

    assertEquals("unexpected text after the value at offset 3", refused.getMessage());
  }

  @Test
  void aTruncatedObjectIsRefused() {
    JsonException refused = assertThrows(JsonException.class, () -> Json.parse("{\"a\": "));

    assertEquals("the text ends inside a value at offset 6", refused.getMessage());
  }

  @Test
  void aMemberWithoutAColonIsRefused() {
    JsonException refused = assertThrows(JsonException.class, () -> Json.parse("{\"a\" 1}"));

    assertEquals("expected ':' at offset 5", refused.getMessage());
  }

  @Test
  void anUnquotedWordIsRefused() {
    JsonException refused = assertThrows(JsonException.class, () -> Json.parse("{\"a\": nope}"));

    assertEquals("unexpected character 'n' at offset 6", refused.getMessage());
  }

  @Test
  void aRawControlCharacterInAStringIsRefused() {
    JsonException refused = assertThrows(JsonException.class, () -> Json.parse("\"a\nb\""));

    assertEquals("a string holds a raw control character at offset 2", refused.getMessage());
  }

  @Test
  void aBadEscapeIsRefused() {
    JsonException refused = assertThrows(JsonException.class, () -> Json.parse("\"\\q\""));

    assertEquals("unknown escape '\\q' at offset 2", refused.getMessage());
  }

  @Test
  void parseObjectRefusesAnotherKindOfValue() {
    JsonException refused = assertThrows(JsonException.class, () -> Json.parseObject("[1]"));

    assertEquals("the text is not a JSON object", refused.getMessage());
  }

  @Test
  void aStringIsWrittenWithItsEscapes() {
    assertEquals("\"a\\\"b\\\\c\\n\\u0001\"", Json.quote("a\"b\\c\n\u0001"));
  }

  @Test
  void anObjectIsWrittenInTheOrderOfItsMembers() {
    java.util.LinkedHashMap<String, Object> object = new java.util.LinkedHashMap<>();
    object.put("iss", "me");
    object.put("exp", 1_700_000_060L);

    assertEquals("{\"iss\":\"me\",\"exp\":1700000060}", Json.write(object));
  }

  @SuppressWarnings("unchecked")
  private static Map<String, Object> withoutNulls(Object parsed) {
    Map<String, Object> members = new java.util.LinkedHashMap<>((Map<String, Object>) parsed);
    members.values().removeIf(java.util.Objects::isNull);
    return members;
  }
}
