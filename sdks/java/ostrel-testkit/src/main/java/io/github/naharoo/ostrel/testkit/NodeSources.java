package io.github.naharoo.ostrel.testkit;

import java.util.Map;

/**
 * Where a test kit takes its node from, by `OSTREL_BIN`, else `OSTREL_IMAGE`, else the released
 * image.
 */
public final class NodeSources {
  private static final String RELEASED_IMAGE = "ghcr.io/naharoo/ostrel";

  private NodeSources() {}

  /**
   * The node a kit starts: `OSTREL_BIN`, else `OSTREL_IMAGE`, else the released image of {@code
   * version}. It never falls back from one to another.
   *
   * @param environment where `OSTREL_BIN` and `OSTREL_IMAGE` are read from
   * @param version the version of the SDK, which names the released image
   * @return the source
   * @throws NodeSourceError if `OSTREL_BIN` or `OSTREL_IMAGE` is set to nothing
   */
  public static NodeSource resolve(Map<String, String> environment, String version) {
    String binary = named(environment, "OSTREL_BIN");
    String image = named(environment, "OSTREL_IMAGE");
    if (binary != null) {
      return new NodeSource.Binary(binary, "OSTREL_BIN=" + binary);
    }
    if (image != null) {
      return new NodeSource.Image(image, "OSTREL_IMAGE=" + image);
    }
    String reference = RELEASED_IMAGE + ":" + version;
    return new NodeSource.Image(reference, "the released image " + reference);
  }

  private static String named(Map<String, String> environment, String name) {
    String value = environment.get(name);
    if ("".equals(value)) {
      throw new NodeSourceError("`" + name + "` is set and empty; unset it or name what it takes");
    }
    return value;
  }
}
