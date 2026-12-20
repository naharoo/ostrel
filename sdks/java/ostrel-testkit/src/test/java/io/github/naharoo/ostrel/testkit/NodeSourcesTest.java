package io.github.naharoo.ostrel.testkit;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;

import java.util.Map;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.ValueSource;

class NodeSourcesTest {
  @Test
  void isTheLocalBinaryOstrelBinNamesBeforeAnythingElse() {
    NodeSource source =
        NodeSources.resolve(
            Map.of("OSTREL_BIN", "/usr/bin/ostrel", "OSTREL_IMAGE", "ostrel:dev"), "0.1.0");

    assertEquals(new NodeSource.Binary("/usr/bin/ostrel", "OSTREL_BIN=/usr/bin/ostrel"), source);
  }

  @Test
  void isTheImageOstrelImageNamesWhereNoBinaryIsNamed() {
    NodeSource source = NodeSources.resolve(Map.of("OSTREL_IMAGE", "ostrel:0.1.0"), "0.1.0");

    assertEquals(new NodeSource.Image("ostrel:0.1.0", "OSTREL_IMAGE=ostrel:0.1.0"), source);
  }

  @Test
  void isTheReleasedImageOfTheVersionOfTheSdkWhereNeitherIsNamed() {
    NodeSource source = NodeSources.resolve(Map.of(), "0.3.1");

    assertEquals(
        new NodeSource.Image(
            "ghcr.io/naharoo/ostrel:0.3.1", "the released image ghcr.io/naharoo/ostrel:0.3.1"),
        source);
  }

  @ParameterizedTest
  @ValueSource(strings = {"OSTREL_BIN", "OSTREL_IMAGE"})
  void isRefusedWhereNameIsSetAndEmpty(String name) {
    NodeSourceError error =
        assertThrows(NodeSourceError.class, () -> NodeSources.resolve(Map.of(name, ""), "0.1.0"));

    assertEquals(
        "`" + name + "` is set and empty; unset it or name what it takes", error.getMessage());
  }
}
