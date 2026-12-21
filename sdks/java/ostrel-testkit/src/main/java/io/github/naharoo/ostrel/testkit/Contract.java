package io.github.naharoo.ostrel.testkit;

/**
 * A contract to push through the control port of a dev node: its package and the descriptor set
 * that holds it.
 */
public final class Contract {
  private final String packageName;
  private final byte[] descriptorSet;

  /**
   * The contract of `packageName`, held by `descriptorSet`.
   *
   * @param packageName the package of the contract's files
   * @param descriptorSet the descriptor set
   */
  public Contract(String packageName, byte[] descriptorSet) {
    this.packageName = packageName;
    this.descriptorSet = descriptorSet.clone();
  }

  /**
   * The package of the contract's files.
   *
   * @return the package
   */
  public String packageName() {
    return packageName;
  }

  /**
   * The descriptor set that holds the contract.
   *
   * @return the descriptor set
   */
  public byte[] descriptorSet() {
    return descriptorSet.clone();
  }
}
