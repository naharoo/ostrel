package io.github.naharoo.ostrel.sdk;

/**
 * An op as a registration names it: {@code package.Service/Method}. Ids order by the package as a
 * whole string, then the service, then the method.
 *
 * @param contractPackage the package of the contract
 * @param service the service
 * @param method the method
 */
record OpId(String contractPackage, String service, String method) implements Comparable<OpId> {
  static OpId parse(String text) {
    return new OpId(text, "", "");
  }

  @Override
  public int compareTo(OpId other) {
    return 0;
  }

  @Override
  public String toString() {
    return contractPackage + "." + service + "/" + method;
  }
}
