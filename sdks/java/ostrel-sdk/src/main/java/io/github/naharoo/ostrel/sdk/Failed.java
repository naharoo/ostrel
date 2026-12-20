package io.github.naharoo.ostrel.sdk;

/**
 * Why an attempt ended {@code RESPONDER_FAILED}: the fixed text of this runtime, never a handler's.
 */
enum Failed {
  PANICKED("the handler panicked", ""),
  UNDECLARED("the handler failed with an error the op does not declare", "UNDECLARED_ERROR"),
  DRAIN_TIMEOUT("the responder stopped before the handler finished", "DRAIN_TIMEOUT"),
  NO_HANDLER("the responder serves no handler for the op", ""),
  UNREADABLE_INVOCATION("the responder cannot read the invocation", ""),
  UNKNOWN_REGISTRATION("the responder holds no registration of the invocation", ""),
  WRONG_PATTERN("the handler of the op serves another exchange pattern than the invocation", "");

  private final String detail;
  private final String detailCode;

  Failed(String detail, String detailCode) {
    this.detail = detail;
    this.detailCode = detailCode;
  }

  String detail() {
    return detail;
  }

  String detailCode() {
    return detailCode;
  }
}
