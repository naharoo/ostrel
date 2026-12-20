package io.github.naharoo.ostrel.sdk;

/** Whether a runtime version is inside the caret range a stub declares. */
final class RuntimeRange {
  /** The outcome of checking a runtime against a range. */
  enum Admission {
    ADMITTED,
    OUTSIDE,
    MALFORMED_RANGE,
    MALFORMED_RUNTIME
  }

  private record Version(long major, long minor, long patch, String preRelease) {
    boolean atLeast(Version bound) {
      if (major != bound.major) {
        return Long.compareUnsigned(major, bound.major) > 0;
      }
      if (minor != bound.minor) {
        return Long.compareUnsigned(minor, bound.minor) > 0;
      }
      if (patch != bound.patch) {
        return Long.compareUnsigned(patch, bound.patch) > 0;
      }
      if (bound.preRelease == null || preRelease == null) {
        return true;
      }
      return comparePreReleases(preRelease, bound.preRelease) >= 0;
    }

    boolean ofRelease(Version other) {
      return major == other.major && minor == other.minor && patch == other.patch;
    }

    Version endOfCaretRange() {
      if (major != 0) {
        return new Version(major + 1, 0, 0, null);
      }
      if (minor != 0) {
        return new Version(0, minor + 1, 0, null);
      }
      return new Version(0, 0, patch + 1, null);
    }

    boolean inRangeFrom(Version lower) {
      if (preRelease != null && !(lower.preRelease != null && ofRelease(lower))) {
        return false;
      }
      return atLeast(lower) && !atLeast(lower.endOfCaretRange());
    }
  }

  private RuntimeRange() {}

  /**
   * Whether {@code runtime} is inside {@code required}, a caret range of three numbers and an
   * optional pre-release.
   */
  static Admission admission(String required, String runtime) {
    if (!required.startsWith("^")) {
      return Admission.MALFORMED_RANGE;
    }
    Version lower = version(required.substring(1), false);
    if (lower == null) {
      return Admission.MALFORMED_RANGE;
    }
    Version linked = version(runtime, true);
    if (linked == null) {
      return Admission.MALFORMED_RUNTIME;
    }
    return linked.inRangeFrom(lower) ? Admission.ADMITTED : Admission.OUTSIDE;
  }

  private static Version version(String text, boolean buildAllowed) {
    int[] at = {0};
    Long major = number(text, at);
    if (major == null || !dot(text, at)) {
      return null;
    }
    Long minor = number(text, at);
    if (minor == null || !dot(text, at)) {
      return null;
    }
    Long patch = number(text, at);
    if (patch == null) {
      return null;
    }
    String preRelease = null;
    String rest = text.substring(at[0]);
    if (rest.startsWith("-")) {
      int build = rest.indexOf('+');
      String pre = build < 0 ? rest.substring(1) : rest.substring(1, build);
      if (!isPreRelease(pre)) {
        return null;
      }
      preRelease = pre;
      rest = build < 0 ? "" : rest.substring(build);
    }
    boolean allowed = rest.isEmpty() || (rest.startsWith("+") && buildAllowed);
    return allowed ? new Version(major, minor, patch, preRelease) : null;
  }

  private static boolean dot(String text, int[] at) {
    if (at[0] < text.length() && text.charAt(at[0]) == '.') {
      at[0]++;
      return true;
    }
    return false;
  }

  private static Long number(String text, int[] at) {
    int start = at[0];
    int end = start;
    while (end < text.length() && text.charAt(end) >= '0' && text.charAt(end) <= '9') {
      end++;
    }
    if (end == start) {
      return null;
    }
    try {
      long value = Long.parseUnsignedLong(text.substring(start, end));
      at[0] = end;
      return value;
    } catch (NumberFormatException overflow) {
      return null;
    }
  }

  private static boolean isPreRelease(String text) {
    for (String identifier : text.split("\\.", -1)) {
      if (identifier.isEmpty()) {
        return false;
      }
      for (int index = 0; index < identifier.length(); index++) {
        char character = identifier.charAt(index);
        boolean allowed =
            (character >= '0' && character <= '9')
                || (character >= 'a' && character <= 'z')
                || (character >= 'A' && character <= 'Z')
                || character == '-';
        if (!allowed) {
          return false;
        }
      }
    }
    return true;
  }

  private static boolean isNumeric(String identifier) {
    return identifier.chars().allMatch(character -> character >= '0' && character <= '9');
  }

  private static int comparePreReleases(String left, String right) {
    String[] first = left.split("\\.", -1);
    String[] second = right.split("\\.", -1);
    for (int index = 0; index < Math.min(first.length, second.length); index++) {
      int order = compareIdentifiers(first[index], second[index]);
      if (order != 0) {
        return order;
      }
    }
    return Integer.compare(first.length, second.length);
  }

  private static int compareIdentifiers(String left, String right) {
    boolean leftNumeric = isNumeric(left);
    boolean rightNumeric = isNumeric(right);
    if (leftNumeric && rightNumeric) {
      return left.length() == right.length()
          ? Integer.signum(left.compareTo(right))
          : Integer.compare(left.length(), right.length());
    }
    if (leftNumeric) {
      return -1;
    }
    if (rightNumeric) {
      return 1;
    }
    return Integer.signum(left.compareTo(right));
  }
}
