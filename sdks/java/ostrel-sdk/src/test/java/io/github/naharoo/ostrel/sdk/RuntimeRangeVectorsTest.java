package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;
import java.util.Map;
import org.junit.jupiter.api.Test;

/** The vectors every runtime of the SDKs answers the same way. */
class RuntimeRangeVectorsTest {
  private static final Path VECTORS =
      Path.of("..", "..", "conformance", "vectors", "runtime-range.json");

  @Test
  @SuppressWarnings("unchecked")
  void everySharedVectorIsAnsweredAsTheRustRuntimeAnswersIt() throws IOException {
    Map<String, Object> file = Json.parseObject(Files.readString(VECTORS, StandardCharsets.UTF_8));
    List<Map<String, Object>> cases = (List<Map<String, Object>>) file.get("cases");
    assertFalse(cases.isEmpty());
    for (Map<String, Object> vector : cases) {
      String required = (String) vector.get("required");
      String runtime = (String) vector.get("runtime");
      String expected = ((String) vector.get("expected")).toUpperCase(java.util.Locale.ROOT);
      assertEquals(
          RuntimeRange.Admission.valueOf(expected),
          RuntimeRange.admission(required, runtime),
          "required `" + required + "` of runtime `" + runtime + "`");
    }
    assertEquals(85, cases.size());
  }
}
