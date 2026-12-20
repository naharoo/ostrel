package io.github.naharoo.ostrel.testkit;

/** The node refused a contract pushed through its control port. */
public final class ContractRefused extends RuntimeException {
  private static final long serialVersionUID = 1L;

  /** The package of the contract that was refused. */
  private final String contract;

  /** The status the control port answered with. */
  private final int status;

  /** What the control port said, in its own words. */
  private final String body;

  ContractRefused(String contract, int status, String body) {
    super("the node refused the contract `" + contract + "` with status " + status + ": " + body);
    this.contract = contract;
    this.status = status;
    this.body = body;
  }

  /**
   * The package of the contract that was refused.
   *
   * @return the package
   */
  public String contract() {
    return contract;
  }

  /**
   * The status the control port answered with.
   *
   * @return the status
   */
  public int status() {
    return status;
  }

  /**
   * What the control port said, in its own words.
   *
   * @return the body
   */
  public String body() {
    return body;
  }
}
