// Builds records for the tests. Every function takes overrides, so that a test shows only what it changes.
import { type Cbor, encode } from "../src/cbor.ts";
import { publicKeyFromSeed, sign } from "../src/ed25519.ts";
import { type Identity, deriveIdentity } from "../src/identity.ts";
import { sha256 } from "../src/hash.ts";
import { signingMessage } from "../src/record.ts";

export const NET = Uint8Array.of(1, 2, 3, 4, 5, 6, 7, 8);
export const NOW = 1_800_000_000_000n;
export const GEN = NOW / 1000n;
export const D_MAX = 34_560_000n;
export const DAY = 86_400_000n;

export type Fields = Record<number, Cbor | undefined>;

export const owner: Identity = deriveIdentity(new Uint8Array(32).fill(1), 0, NET);
export const workingSeed = new Uint8Array(32).fill(2);
export const workingKey = Uint8Array.of(1, ...publicKeyFromSeed(workingSeed));

/** Integer-keyed map; `undefined` leaves a field out. */
export function fields(base: Fields, changes: Fields = {}): Map<bigint, Cbor> {
  const result = new Map<bigint, Cbor>();
  for (const [key, value] of Object.entries({ ...base, ...changes })) {
    if (value !== undefined) result.set(BigInt(key), value);
  }
  return result;
}

export function wire(payload: Uint8Array, seed: Uint8Array): Uint8Array {
  return encode([payload, sign(signingMessage(sha256(payload)), seed)]);
}

export function inception(envelope: Fields = {}, body: Fields = {}, seed: Uint8Array = owner.rootSeed): Uint8Array {
  const base: Fields = {
    0: 1n, 1: NET, 2: "id.inception", 3: new Uint8Array(32), 4: new Uint8Array(0), 5: 0n, 6: 0n,
    7: false, 8: [0n], 9: [], 10: fields({ 0: owner.rootPub, 1: 0n, 2: sha256(owner.nextRootPub) }, body),
  };
  return wire(encode(fields(base, envelope)), seed);
}

export function delegation(body: Fields = {}, envelope: Fields = {}, seed: Uint8Array = owner.rootSeed): Uint8Array {
  const merged = fields({ 0: GEN, 1: workingKey, 2: ["announce"], 3: GEN, 4: GEN + 1000n }, body);
  const notAfter = merged.get(4n);
  const base: Fields = {
    0: 1n, 1: NET, 2: "id.delegation", 3: owner.serverId, 4: new TextEncoder().encode("node"), 5: NOW,
    6: typeof notAfter === "bigint" ? notAfter * 1000n : 0n, 7: false, 8: [0n], 9: [], 10: merged,
  };
  return wire(encode(fields(base, envelope)), seed);
}

export function record(envelope: Fields = {}, seed: Uint8Array = workingSeed): Uint8Array {
  const base: Fields = {
    0: 1n, 1: NET, 2: "server.announce", 3: owner.serverId, 4: new Uint8Array(0), 5: NOW, 6: NOW + 60_000n,
    7: false, 8: [1n, "node", GEN], 9: [], 10: new Map(),
  };
  return wire(encode(fields(base, envelope)), seed);
}
