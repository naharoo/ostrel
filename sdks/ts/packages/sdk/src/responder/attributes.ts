export type AttributeKind =
  | { readonly kind: 'string'; readonly value: string }
  | { readonly kind: 'bool'; readonly value: boolean }
  | { readonly kind: 'int'; readonly value: bigint }
  | { readonly kind: 'stringList'; readonly value: readonly string[] };

/** One value of an attribute, in the type the node resolved it to. */
export class AttributeValue {
  readonly #of: AttributeKind;

  constructor(of: AttributeKind) {
    this.#of = of;
  }

  asBool(): boolean | undefined {
    return this.#of.kind === 'bool' ? this.#of.value : undefined;
  }

  /** A 64-bit integer, exact whatever its size. */
  asInt(): bigint | undefined {
    return this.#of.kind === 'int' ? this.#of.value : undefined;
  }

  asString(): string | undefined {
    return this.#of.kind === 'string' ? this.#of.value : undefined;
  }

  asStringList(): readonly string[] | undefined {
    return this.#of.kind === 'stringList' ? this.#of.value : undefined;
  }
}

/** The attributes the node resolved for an identity, read by name. */
export class Attributes {
  readonly #fields: ReadonlyMap<string, AttributeValue>;

  constructor(fields: ReadonlyMap<string, AttributeKind>) {
    this.#fields = new Map([...fields].map(([name, kind]) => [name, new AttributeValue(kind)]));
  }

  get size(): number {
    return this.#fields.size;
  }

  get(name: string): AttributeValue | undefined {
    return this.#fields.get(name);
  }

  entries(): IterableIterator<[string, AttributeValue]> {
    return this.#fields.entries();
  }
}
