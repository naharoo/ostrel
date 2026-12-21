package io.github.naharoo.ostrel.sdk;

import java.util.Comparator;

/**
 * An op as a registration names it: {@code package.Service/Method}. Ids order by the package as a
 * whole string, then the service, then the method, which is the order the Rust SDK sends the ops of
 * a registration in. Two ids are equal exactly when their texts are.
 *
 * @param contractPackage the package of the contract
 * @param service the service
 * @param method the method
 */
record OpId(String contractPackage, String service, String method) implements Comparable<OpId> {
  private static final Comparator<OpId> ORDER =
      Comparator.comparing(OpId::contractPackage)
          .thenComparing(OpId::service)
          .thenComparing(OpId::method);

  /**
   * Reads an op id.
   *
   * @throws IllegalArgumentException if the text is none, saying why
   */
  static OpId parse(String text) {
    if (text.isEmpty()) {
      throw new IllegalArgumentException("OpId is empty");
    }
    int slash = text.indexOf('/');
    if (slash < 0) {
      throw new IllegalArgumentException("OpId must separate the service from the method with `/`");
    }
    String method = text.substring(slash + 1);
    if (method.isEmpty()) {
      throw new IllegalArgumentException("OpId has no method after `/`");
    }
    String qualified = text.substring(0, slash);
    int dot = qualified.lastIndexOf('.');
    if (dot < 0) {
      throw new IllegalArgumentException("OpId has no package before the service");
    }
    String contractPackage = qualified.substring(0, dot);
    String service = qualified.substring(dot + 1);
    if (service.isEmpty()) {
      throw new IllegalArgumentException("OpId has no service before `/`");
    }
    if (contractPackage.isEmpty()) {
      throw new IllegalArgumentException("OpId has no package before the service");
    }
    if (!isIdentifier(service)) {
      throw new IllegalArgumentException(
          "OpId service `" + service + "` is not a protobuf identifier");
    }
    if (!isIdentifier(method)) {
      throw new IllegalArgumentException(
          "OpId method `" + method + "` is not a protobuf identifier");
    }
    String invalid = packageFault(contractPackage);
    if (invalid != null) {
      throw new IllegalArgumentException("OpId package is invalid: " + invalid);
    }
    return new OpId(contractPackage, service, method);
  }

  @Override
  public int compareTo(OpId other) {
    return ORDER.compare(this, other);
  }

  @Override
  public String toString() {
    return contractPackage + "." + service + "/" + method;
  }

  private static String packageFault(String contractPackage) {
    for (String segment : contractPackage.split("\\.", -1)) {
      if (!isIdentifier(segment)) {
        return "contract package segment `" + segment + "` is not a protobuf identifier";
      }
    }
    String last = contractPackage.substring(contractPackage.lastIndexOf('.') + 1);
    if (!isMajorVersion(last)) {
      return "contract package must end with a major version segment such as `v1` or `v2beta1`,"
          + " found `"
          + last
          + "`";
    }
    return null;
  }

  private static boolean isIdentifier(String text) {
    if (text.isEmpty()) {
      return false;
    }
    char first = text.charAt(0);
    if (!(isAsciiLetter(first) || first == '_')) {
      return false;
    }
    for (int index = 1; index < text.length(); index++) {
      char next = text.charAt(index);
      if (!(isAsciiLetter(next) || isAsciiDigit(next) || next == '_')) {
        return false;
      }
    }
    return true;
  }

  private static boolean isMajorVersion(String segment) {
    if (!segment.startsWith("v")) {
      return false;
    }
    String numbered = segment.substring(1);
    int digits = 0;
    while (digits < numbered.length() && isAsciiDigit(numbered.charAt(digits))) {
      digits++;
    }
    if (!isPositiveWithoutLeadingZero(numbered.substring(0, digits))) {
      return false;
    }
    String preRelease = numbered.substring(digits);
    if (preRelease.isEmpty()) {
      return true;
    }
    if (preRelease.startsWith("alpha")) {
      return isPositiveWithoutLeadingZero(preRelease.substring("alpha".length()));
    }
    if (preRelease.startsWith("beta")) {
      return isPositiveWithoutLeadingZero(preRelease.substring("beta".length()));
    }
    return false;
  }

  private static boolean isPositiveWithoutLeadingZero(String text) {
    if (text.isEmpty() || text.charAt(0) < '1' || text.charAt(0) > '9') {
      return false;
    }
    return text.chars().allMatch(character -> character >= '0' && character <= '9');
  }

  private static boolean isAsciiLetter(char character) {
    return (character >= 'a' && character <= 'z') || (character >= 'A' && character <= 'Z');
  }

  private static boolean isAsciiDigit(char character) {
    return character >= '0' && character <= '9';
  }
}
