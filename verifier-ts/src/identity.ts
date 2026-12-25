// CRUST-2, sections 1 to 3: the recovery phrase, key derivation, the inception and the ServerID.
import { hkdfSync } from "node:crypto";
import { readFileSync } from "node:fs";
import { type Cbor, concat, encode } from "./cbor.ts";
import { publicKeyFromSeed, sign } from "./ed25519.ts";
import { sha256 } from "./hash.ts";
import { signingMessage } from "./record.ts";

export class InvalidPhrase extends Error {}

export interface Identity {
  rootSeed: Uint8Array;
  rootPub: Uint8Array;
  nextRootSeed: Uint8Array;
  nextRootPub: Uint8Array;
  inceptionPayload: Uint8Array;
  inceptionWire: Uint8Array;
  serverId: Uint8Array;
}

const words = readFileSync(new URL("./bip39-english.txt", import.meta.url), "ascii").trimEnd().split("\n");
const wordIndex = new Map(words.map((word, index) => [word, index]));

const ascii = (text: string) => new TextEncoder().encode(text);

/** Returns the 32 bytes of entropy and throws `InvalidPhrase` if the text is not a phrase. */
export function decodePhrase(text: string): Uint8Array {
  // `toLowerCase` alone would also change letters outside ASCII, such as the Kelvin sign.
  const lower = text.replace(/[A-Z]/g, (letter) => letter.toLowerCase());
  const phrase = lower.split(/[\t\n\f\r ]+/).filter((word) => word !== "");
  if (phrase.length !== 24) throw new InvalidPhrase("a phrase has 24 words");

  let bits = 0n;
  for (const word of phrase) {
    const index = wordIndex.get(word);
    if (index === undefined) throw new InvalidPhrase("a word is not in the list");
    bits = (bits << 11n) | BigInt(index);
  }
  const bytes = Buffer.from(bits.toString(16).padStart(66, "0"), "hex");
  const entropy = Uint8Array.from(bytes.subarray(0, 32));
  if (sha256(entropy)[0] !== bytes[32]) throw new InvalidPhrase("the checksum does not match");
  return entropy;
}

export function deriveIdentity(entropy: Uint8Array, index: number, net: Uint8Array): Identity {
  if (entropy.length !== 32) throw new RangeError("the entropy has 32 bytes");
  if (!Number.isInteger(index) || index < 0 || index >= 2 ** 32) throw new RangeError("the identity number has 32 bits");

  const rootSeed = deriveSeed(entropy, "crustline/root", index);
  const nextRootSeed = deriveSeed(entropy, "crustline/root-next", index);
  const rootPub = taggedPublicKey(rootSeed);
  const nextRootPub = taggedPublicKey(nextRootSeed);

  const body = new Map<bigint, Cbor>([[0n, rootPub], [1n, BigInt(index)], [2n, sha256(nextRootPub)]]);
  const inceptionPayload = encode(new Map<bigint, Cbor>([
    [0n, 1n],
    [1n, net],
    [2n, "id.inception"],
    [3n, new Uint8Array(32)],
    [4n, new Uint8Array(0)],
    [5n, 0n],
    [6n, 0n],
    [7n, false],
    [8n, [0n]],
    [9n, []],
    [10n, body],
  ]));
  const inceptionWire = encode([inceptionPayload, sign(signingMessage(sha256(inceptionPayload)), rootSeed)]);
  return { rootSeed, rootPub, nextRootSeed, nextRootPub, inceptionPayload, inceptionWire, serverId: serverIdOf(inceptionPayload) };
}

export function serverIdOf(inceptionPayload: Uint8Array): Uint8Array {
  return sha256(ascii("crustline/v1/id\0"), inceptionPayload);
}

function deriveSeed(entropy: Uint8Array, label: string, index: number): Uint8Array {
  const suffix = new Uint8Array(4);
  new DataView(suffix.buffer).setUint32(0, index);
  return new Uint8Array(hkdfSync("sha256", entropy, new Uint8Array(0), concat(ascii(label), suffix), 32));
}

/** The form of CRUST-1, section 5: an algorithm byte and the key. */
function taggedPublicKey(seed: Uint8Array): Uint8Array {
  return Uint8Array.of(1, ...publicKeyFromSeed(seed));
}
