package io.github.naharoo.ostrel.testkit;

/**
 * `OSTREL_BIN` or `OSTREL_IMAGE` is set to nothing, which never falls through to another source.
 */
public final class NodeSourceError extends RuntimeException {
  private static final long serialVersionUID = 1L;

  NodeSourceError(String message) {
    super(message);
  }
}
