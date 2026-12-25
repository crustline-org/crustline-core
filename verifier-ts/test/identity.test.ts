// CRUST-2, sections 1 to 3.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { InvalidPhrase, decodePhrase, deriveIdentity } from "../src/identity.ts";
import { Verifier } from "../src/verifier.ts";
import { NET, NOW } from "./support.ts";

// The well-known BIP-39 vector for 32 zero bytes.
const zeros = "abandon ".repeat(23) + "art";

test("the word list is the one the specification names", () => {
  const digest = createHash("sha256").update(readFileSync(new URL("../src/bip39-english.txt", import.meta.url))).digest("hex");
  assert.equal(digest, "2f5eed53a4727b4bf8880d8f3f199efc90e58503646d9ff8eff3a2ed3b24dbda");
});

test("phrases are decoded regardless of case and spacing", () => {
  assert.deepEqual(decodePhrase(zeros), new Uint8Array(32));
  assert.deepEqual(decodePhrase(` \t${zeros.toUpperCase().replaceAll(" ", " \r\n\f")}\n`), new Uint8Array(32));
  assert.deepEqual(decodePhrase("zoo ".repeat(23) + "vote"), new Uint8Array(32).fill(255));
});

test("wrong phrases are refused", () => {
  for (const p of ["", "abandon ".repeat(24), zeros + " art", "abandon ".repeat(11) + "about", zeros.replace("art", "arts"),
    zeros.replaceAll(" ", "\u00a0"), "abandon ".repeat(23) + "constructor"]) {
    assert.throws(() => decodePhrase(p), InvalidPhrase, p);
  }
});

test("only ASCII letters are lowered", () => {
  const phrase = "height sort kit bus spring settle stadium deny manage recall please wide dog alone slam match valley club olive gentle scene expose resemble art";
  assert.equal(decodePhrase(phrase.replace("k", "K")).length, 32);
  // The Kelvin sign becomes "k" under Unicode rules.
  assert.throws(() => decodePhrase(phrase.replace("k", "\u212a")), InvalidPhrase);
});

test("an identity is reproducible and depends on index and network", () => {
  const entropy = new Uint8Array(32);
  const id = (index: number, net: Uint8Array) => Buffer.from(deriveIdentity(entropy, index, net).serverId).toString("hex");
  assert.equal(id(0, NET), id(0, NET));
  assert.equal(new Set([id(0, NET), id(1, NET), id(0, new Uint8Array(8))]).size, 3);
  assert.throws(() => deriveIdentity(entropy, 2 ** 32, NET), RangeError);
});

test("the derived inception is accepted", () => {
  const { inceptionWire } = deriveIdentity(new Uint8Array(32), 2 ** 32 - 1, NET);
  assert.equal(new Verifier(NET).process(inceptionWire, NOW), "ok");
});
