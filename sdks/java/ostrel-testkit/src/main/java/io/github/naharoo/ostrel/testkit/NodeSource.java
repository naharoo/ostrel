package io.github.naharoo.ostrel.testkit;

/**
 * Where a test kit takes its node from: a binary run as {@code ostrel dev}, or an image run by
 * docker.
 */
public sealed interface NodeSource {
  /**
   * Names the setting that chose this source, for a message.
   *
   * @return how to name this source in a message
   */
  String describe();

  /**
   * A local {@code ostrel} binary, run as {@code ostrel dev}.
   *
   * @param path the binary
   * @param describe how to name this source in a message
   */
  record Binary(String path, String describe) implements NodeSource {}

  /**
   * A container image, run as {@code ostrel dev}.
   *
   * @param reference the image
   * @param describe how to name this source in a message
   */
  record Image(String reference, String describe) implements NodeSource {}
}
