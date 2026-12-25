// The CBOR profile of CRUST-1, section 2.

export type CborMap = Map<bigint, Cbor> | Map<string, Cbor>;
export type Cbor = bigint | Uint8Array | string | boolean | null | Cbor[] | CborMap;

export class InvalidCbor extends Error {}

const MAX_DEPTH = 8;
const MAX_ITEMS = 1024;

const UNSIGNED = 0;
const NEGATIVE = 1;
const BYTES = 2;
const TEXT = 3;
const ARRAY = 4;
const MAP = 5;
const TAG = 6;

/** Decodes exactly one item and throws `InvalidCbor` if any rule of the profile is broken. */
export function decode(input: Uint8Array): Cbor {
  const decoder = new Decoder(input);
  const value = decoder.item(1);
  if (decoder.remaining !== 0) throw new InvalidCbor("bytes after the top-level item");
  return value;
}

class Decoder {
  readonly #input: Uint8Array;
  readonly #view: DataView;
  // A byte order mark is ordinary text here, so the decoder must not strip it.
  readonly #utf8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
  #position = 0;
  #items = 0;

  constructor(input: Uint8Array) {
    this.#input = input;
    this.#view = new DataView(input.buffer, input.byteOffset, input.byteLength);
  }

  get remaining(): number {
    return this.#input.length - this.#position;
  }

  item(depth: number): Cbor {
    if (depth > MAX_DEPTH) throw new InvalidCbor("nested too deeply");
    if (++this.#items > MAX_ITEMS) throw new InvalidCbor("too many items");

    const initial = this.#take(1)[0]!;
    const major = initial >> 5;
    const info = initial & 0x1f;

    if (major === TAG) throw new InvalidCbor("tag");
    if (major > TAG) {
      if (info === 20) return false;
      if (info === 21) return true;
      if (info === 22) return null;
      throw new InvalidCbor("floating-point number or forbidden simple value");
    }

    const argument = this.#argument(info);
    switch (major) {
      case UNSIGNED:
        return argument;
      case NEGATIVE:
        return -1n - argument;
      case BYTES:
        return this.#take(this.#length(argument, 1n));
      case TEXT:
        return this.#text(this.#length(argument, 1n));
      case ARRAY:
        return this.#array(this.#length(argument, 1n), depth);
      default:
        return this.#map(this.#length(argument, 2n), depth);
    }
  }

  #take(length: number): Uint8Array {
    if (length > this.remaining) throw new InvalidCbor("input ends early");
    const start = this.#position;
    this.#position += length;
    return this.#input.subarray(start, this.#position);
  }

  #argument(info: number): bigint {
    if (info < 24) return BigInt(info);
    if (info > 27) throw new InvalidCbor("indefinite length or reserved value");

    const size = 1 << (info - 24);
    const start = this.#position;
    this.#take(size);
    let value: bigint;
    let smallest: bigint;
    switch (size) {
      case 1:
        value = BigInt(this.#view.getUint8(start));
        smallest = 24n;
        break;
      case 2:
        value = BigInt(this.#view.getUint16(start));
        smallest = 1n << 8n;
        break;
      case 4:
        value = BigInt(this.#view.getUint32(start));
        smallest = 1n << 16n;
        break;
      default:
        value = this.#view.getBigUint64(start);
        smallest = 1n << 32n;
    }
    if (value < smallest) throw new InvalidCbor("not the shortest form");
    return value;
  }

  /** Checks a declared length against the remaining bytes, given the least size of one element. */
  #length(declared: bigint, elementSize: bigint): number {
    if (declared * elementSize > BigInt(this.remaining)) throw new InvalidCbor("declared length exceeds input");
    return Number(declared);
  }

  #text(length: number): string {
    const bytes = this.#take(length);
    try {
      return this.#utf8.decode(bytes);
    } catch {
      throw new InvalidCbor("invalid UTF-8");
    }
  }

  #array(length: number, depth: number): Cbor[] {
    const result: Cbor[] = [];
    for (let i = 0; i < length; i++) result.push(this.item(depth + 1));
    return result;
  }

  #map(length: number, depth: number): CborMap {
    const result = new Map<bigint | string, Cbor>();
    let kind: string | undefined;
    let previous: Uint8Array | undefined;
    for (let i = 0; i < length; i++) {
      const start = this.#position;
      const key = this.item(depth + 1);
      if (!isUint(key) && typeof key !== "string") throw new InvalidCbor("forbidden kind of map key");
      if (kind !== undefined && kind !== typeof key) throw new InvalidCbor("map keys of different kinds");
      const encoded = this.#input.subarray(start, this.#position);
      if (previous !== undefined && Buffer.compare(previous, encoded) >= 0) {
        throw new InvalidCbor("map keys out of order or duplicated");
      }
      kind = typeof key;
      previous = encoded;
      result.set(key, this.item(depth + 1));
    }
    return result as CborMap;
  }
}

export function isUint(value: unknown): value is bigint {
  return typeof value === "bigint" && value >= 0n;
}

/** Encodes a value deterministically. The limits on depth and item count are not checked. */
export function encode(value: Cbor): Uint8Array {
  if (value === false) return Uint8Array.of(0xf4);
  if (value === true) return Uint8Array.of(0xf5);
  if (value === null) return Uint8Array.of(0xf6);
  if (typeof value === "bigint") return value >= 0n ? head(UNSIGNED, value) : head(NEGATIVE, -1n - value);
  if (typeof value === "string") {
    const bytes = new TextEncoder().encode(value);
    return concat(head(TEXT, BigInt(bytes.length)), bytes);
  }
  if (value instanceof Uint8Array) return concat(head(BYTES, BigInt(value.length)), value);
  if (Array.isArray(value)) return concat(head(ARRAY, BigInt(value.length)), ...value.map(encode));

  const pairs = Array.from<[bigint | string, Cbor], [Uint8Array, Uint8Array]>(value, ([k, v]) => [encode(k), encode(v)]);
  pairs.sort(([a], [b]) => Buffer.compare(a, b));
  return concat(head(MAP, BigInt(pairs.length)), ...pairs.flat());
}

function head(major: number, argument: bigint): Uint8Array {
  if (argument < 24n) return Uint8Array.of((major << 5) | Number(argument));
  const exponent = argument < 1n << 8n ? 0 : argument < 1n << 16n ? 1 : argument < 1n << 32n ? 2 : 3;
  if (argument >= 1n << 64n) throw new RangeError("integer outside the CBOR range");
  const digits = argument.toString(16).padStart(2 << exponent, "0");
  return concat(Uint8Array.of((major << 5) | (24 + exponent)), Buffer.from(digits, "hex"));
}

export function concat(...parts: Uint8Array[]): Uint8Array {
  return Uint8Array.from(Buffer.concat(parts));
}
