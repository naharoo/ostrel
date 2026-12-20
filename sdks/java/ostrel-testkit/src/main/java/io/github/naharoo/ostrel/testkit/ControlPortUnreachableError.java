package io.github.naharoo.ostrel.testkit;

import java.io.IOException;

/** The control port of a node could not be reached at all. */
public final class ControlPortUnreachableError extends RuntimeException {
  private static final long serialVersionUID = 1L;

  ControlPortUnreachableError(String controlUrl, IOException cause) {
    super("the control port at " + controlUrl + " cannot be reached: " + cause, cause);
  }
}
