// CRUST-1, section 2. The cases are derived from the text, not from the vectors.
import assert from "node:assert/strict";
import { test } from "node:test";
import { type Cbor, InvalidCbor, decode, encode } from "../src/cbor.ts";

const hex = (s: string) => Uint8Array.from(Buffer.from(s.replaceAll(" ", ""), "hex"));

function accepts(encoding: string, value: Cbor) {
  assert.deepEqual(decode(hex(encoding)), value);
  assert.deepEqual(encode(value), hex(encoding));
}

function rejects(...encodings: string[]) {
  for (const e of encodings) assert.throws(() => decode(hex(e)), InvalidCbor, e);
}

test("integers use the shortest form", () => {
  accepts("17", 23n);
  accepts("18 18", 24n);
  accepts("19 0100", 256n);
  accepts("1a 00010000", 65536n);
  accepts("1b 0000000100000000", 4294967296n);
  rejects("18 17", "19 00ff", "1a 0000ffff", "1b 00000000ffffffff", "38 17");
});

test("integers cover the full range without losing precision", () => {
  accepts("1b ffffffffffffffff", 2n ** 64n - 1n);
  accepts("3b ffffffffffffffff", -(2n ** 64n));
  accepts("1b 0020000000000001", 2n ** 53n + 1n);
});

test("reserved additional information and indefinite lengths are refused", () => {
  rejects("1c", "1d", "1e", "1f", "5f 41 00 ff", "7f 61 61 ff", "9f ff", "bf ff", "ff");
});

test("only false, true and null are permitted simple values", () => {
  accepts("f4", false);
  accepts("f5", true);
  accepts("f6", null);
  rejects("f7", "e0", "f0", "f8 14", "f8 20", "f9 0000", "fa 00000000", "fb 0000000000000000");
});

test("tags are refused", () => rejects("c0 00", "d9 d9f7 00"));

test("byte strings and text strings", () => {
  accepts("43 010203", hex("010203"));
  accepts("62 c3a9", "é");
  accepts("63 efbbbf", "\ufeff");
  rejects("58 01 00", "62 c328", "63 eda080", "62 c080", "64 f4908080");
});

test("map keys ascend in encoded order", () => {
  accepts("a2 00 00 18 18 00", new Map<bigint, Cbor>([[0n, 0n], [24n, 0n]]));
  accepts("a2 61 62 00 62 61 61 00", new Map<string, Cbor>([["b", 0n], ["aa", 0n]]));
  rejects("a2 01 00 00 00", "a2 00 00 00 00", "a2 62 61 61 00 61 62 00");
});

test("keys of one map have one permitted kind", () => {
  accepts("a1 00 a1 61 61 00", new Map([[0n, new Map([["a", 0n]])]]));
  rejects("a2 00 00 61 61 00", "a1 20 00", "a1 40 00", "a1 f4 00", "a1 80 00");
});

test("nothing is missing and nothing follows", () => {
  rejects("", "00 00", "18", "42 00", "81", "a1 00", "9b ffffffffffffffff", "5b ffffffffffffffff");
  rejects("bb ffffffffffffffff", "bb 8000000000000000");
});

test("depth is at most 8", () => {
  decode(hex("81".repeat(7) + "00"));
  decode(hex("81".repeat(7) + "80"));
  rejects("81".repeat(8) + "00");
  rejects("a100".repeat(8) + "00");
});

test("item count is at most 1024", () => {
  decode(hex("99 03ff" + "00".repeat(1023)));
  rejects("99 0400" + "00".repeat(1024));
  // An outer array, a map, 511 pairs: 1024 items. One more scalar: 1025.
  const map = "b9 01ff" + Array.from({ length: 511 }, (_, i) => (i < 24 ? i.toString(16).padStart(2, "0")
    : i < 256 ? "18" + i.toString(16).padStart(2, "0") : "19" + i.toString(16).padStart(4, "0")) + "00").join("");
  decode(hex("81" + map));
  rejects("82" + map + "00");
});

test("encoding sorts map keys", () => {
  assert.deepEqual(encode(new Map<bigint, Cbor>([[24n, 0n], [0n, 0n]])), hex("a2 00 00 18 18 00"));
});
