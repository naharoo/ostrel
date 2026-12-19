package io.github.naharoo.ostrel.sdk;

/**
 * What a caller may still send on the channel up of a streaming call: the items and bytes the node
 * granted and the caller has not used. Both numbers are unsigned, as the wire carries them; the
 * holder synchronises access.
 */
final class StreamCredit {
  private long items;
  private long bytes;
  private long grantedItems;
  private long grantedBytes;

  private StreamCredit(long items, long bytes) {
    this.items = items;
    this.bytes = bytes;
    this.grantedItems = items;
    this.grantedBytes = bytes;
  }

  /** A grant of {@code items}, an unsigned 32-bit number, and {@code bytes}, an unsigned 64-bit. */
  static StreamCredit of(int items, long bytes) {
    return new StreamCredit(Integer.toUnsignedLong(items), bytes);
  }

  /** Adds what the node granted; the bytes saturate at the largest number the wire carries. */
  void add(int moreItems, long moreBytes) {
    items += Integer.toUnsignedLong(moreItems);
    bytes = saturatingSum(bytes, moreBytes);
    grantedItems += Integer.toUnsignedLong(moreItems);
    grantedBytes = saturatingSum(grantedBytes, moreBytes);
  }

  /** Every item the node granted, used or not. */
  long grantedItems() {
    return grantedItems;
  }

  /** Every byte the node granted, used or not, as an unsigned 64-bit number. */
  long grantedBytes() {
    return grantedBytes;
  }

  /**
   * Uses one item of {@code length} bytes if the credit covers both, and leaves the credit as it
   * was if not.
   */
  boolean tryTake(long length) {
    if (items == 0 || Long.compareUnsigned(bytes, length) < 0) {
      return false;
    }
    items--;
    bytes -= length;
    return true;
  }

  /** The unused items. */
  long items() {
    return items;
  }

  /** The unused bytes, as an unsigned 64-bit number. */
  long bytes() {
    return bytes;
  }

  private static long saturatingSum(long first, long second) {
    long sum = first + second;
    return Long.compareUnsigned(sum, first) < 0 ? -1L : sum;
  }
}
