// CRUST-1, section 4.
import assert from "node:assert/strict";
import { test } from "node:test";
import sumo from "libsodium-wrappers-sumo";
import { publicKeyFromSeed, sign, verify } from "../src/ed25519.ts";

await sumo.ready;
const hex = (s: string) => Uint8Array.from(Buffer.from(s, "hex"));
const concat = (...parts: Uint8Array[]) => Uint8Array.from(Buffer.concat(parts));

const L = 2n ** 252n + 27742317777372353535851937790883648493n;
const fromLittleEndian = (b: Uint8Array) => BigInt("0x" + Buffer.from(b).reverse().toString("hex"));
const toLittleEndian = (n: bigint) => Uint8Array.from(Buffer.from(n.toString(16).padStart(64, "0"), "hex").reverse());

const seed = new Uint8Array(32).fill(7);
const key = publicKeyFromSeed(seed);
const message = new TextEncoder().encode("message");
const signature = sign(message, seed);

test("RFC 8032, test 1", () => {
  const s = hex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60");
  assert.deepEqual(publicKeyFromSeed(s), hex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"));
  assert.ok(verify(sign(new Uint8Array(0), s), new Uint8Array(0), publicKeyFromSeed(s)));
});

test("a signature fails for another message or key", () => {
  assert.ok(verify(signature, message, key));
  assert.ok(!verify(signature, new Uint8Array(1), key));
  assert.ok(!verify(signature, message, publicKeyFromSeed(new Uint8Array(32))));
});

test("condition 1: S plus the group order is refused", () => {
  const s = fromLittleEndian(signature.subarray(32)) + L;
  assert.ok(!verify(concat(signature.subarray(0, 32), toLittleEndian(s)), message, key));
});

test("conditions 3 and 4: points of small order are refused", () => {
  const identity = hex("01" + "00".repeat(31));
  // With A = R = identity and S = 0 the equation holds for every message.
  assert.ok(!verify(concat(identity, new Uint8Array(32)), message, identity));
  // R = identity and S = k * a satisfy the equation for a normal key.
  const a = sumo.crypto_core_ed25519_scalar_random();
  const A = sumo.crypto_scalarmult_ed25519_base_noclamp(a);
  const k = sumo.crypto_core_ed25519_scalar_reduce(sumo.crypto_hash_sha512(concat(identity, A, message)));
  assert.ok(!verify(concat(identity, sumo.crypto_core_ed25519_scalar_mul(k, a)), message, A));
});

test("condition 5: a mixed-order key is judged without the cofactor", () => {
  const order8 = hex("c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac037a");
  const a = new Uint8Array(32).fill(3, 0, 31);
  const A = sumo.crypto_core_ed25519_add(sumo.crypto_scalarmult_ed25519_base_noclamp(a), order8);
  const seen = { accepted: 0, refused: 0 };
  for (let i = 1; i <= 100; i++) {
    const r = new Uint8Array(32).fill(i, 0, 1);
    const R = sumo.crypto_scalarmult_ed25519_base_noclamp(r);
    const k = sumo.crypto_core_ed25519_scalar_reduce(sumo.crypto_hash_sha512(concat(R, A, message)));
    const S = sumo.crypto_core_ed25519_scalar_add(r, sumo.crypto_core_ed25519_scalar_mul(k, a));
    // [S]B - [k]A = R - [k]T, which equals R only if 8 divides k.
    const expected = k[0]! % 8 === 0;
    assert.equal(verify(concat(R, S), message, A), expected);
    seen[expected ? "accepted" : "refused"]++;
  }
  assert.ok(seen.accepted > 0 && seen.refused > 0);
});
