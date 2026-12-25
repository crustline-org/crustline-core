// CRUST-5, sections 3 and 5: what the node and the player sign, and the key of the player.
import { hkdfSync } from "node:crypto";
import { type Cbor, concat, encode } from "../../verifier-ts/src/cbor.ts";
import { publicKeyFromSeed, sign, verify } from "../../verifier-ts/src/ed25519.ts";
import { sha256 } from "../../verifier-ts/src/hash.ts";

export interface Attempt {
  net: Uint8Array;
  serverId: Uint8Array;
  clientNonce: Uint8Array;
  serverNonce: Uint8Array;
  /** Identifies the key of the certificate of this connection. */
  channel: Uint8Array;
  expires: bigint;
}

const ascii = (text: string) => new TextEncoder().encode(text);
const NODE_LABEL = ascii("crustline/v1/endpoint\0");
const PLAYER_LABEL = ascii("crustline/v1/join\0");
const PLAYER_KEY_LABEL = ascii("crustline/pid/v1");

export function isSignedByNode(attempt: Attempt, key: Uint8Array, signature: Uint8Array): boolean {
  return verify(signature, message(NODE_LABEL, attempt, null), key);
}

export function signAsPlayer(attempt: Attempt, seed: Uint8Array): { player: Uint8Array; signature: Uint8Array } {
  const player = publicKeyFromSeed(seed);
  return { player, signature: sign(message(PLAYER_LABEL, attempt, player), seed) };
}

/** Derives the private key of a player for one server from the account secret. */
export function playerSeed(secret: Uint8Array, serverId: Uint8Array): Uint8Array {
  return new Uint8Array(hkdfSync("sha256", secret, new Uint8Array(0), concat(PLAYER_KEY_LABEL, serverId), 32));
}

function message(label: Uint8Array, attempt: Attempt, player: Uint8Array | null): Uint8Array {
  const { net, serverId, clientNonce, serverNonce, channel, expires } = attempt;
  const values: Cbor[] = [net, serverId, clientNonce, serverNonce, channel, expires, player];
  return concat(label, sha256(encode(new Map(values.map((value, key) => [BigInt(key), value])))));
}
