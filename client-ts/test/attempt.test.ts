// The signed messages and player keys of docs/spec/vectors/join.json.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { publicKeyFromSeed, sign } from "../../verifier-ts/src/ed25519.ts";
import { type Attempt, isSignedByNode, playerSeed, signAsPlayer } from "../src/attempt.ts";

const vectors = JSON.parse(readFileSync(new URL("../../docs/spec/vectors/join.json", import.meta.url), "utf8"));
const bytes = (hex: string) => Uint8Array.from(Buffer.from(hex, "hex"));
const hex = (value: Uint8Array) => Buffer.from(value).toString("hex");

const attemptOf = (vector: Record<string, string>): Attempt => ({
  net: bytes(vector["net"]!),
  serverId: bytes(vector["server_id"]!),
  clientNonce: bytes(vector["client_nonce"]!),
  serverNonce: bytes(vector["server_nonce"]!),
  channel: bytes(vector["channel"]!),
  expires: BigInt(vector["expires"]!),
});

vectors.player_keys.forEach((vector: Record<string, string>, i: number) => {
  test(`join.json: player key ${i}`, () => {
    const seed = playerSeed(bytes(vector["secret"]!), bytes(vector["server_id"]!));
    assert.equal(hex(seed), vector["seed"]);
    assert.equal(hex(publicKeyFromSeed(seed)), vector["public_key"]);
  });
});

vectors.attempts.forEach((vector: Record<string, string>, i: number) => {
  test(`join.json: attempt ${i}`, () => {
    const attempt = attemptOf(vector);
    assert.ok(isSignedByNode(attempt, bytes(vector["node_key"]!), bytes(vector["node_signature"]!)));
    const { player, signature } = signAsPlayer(attempt, bytes(vector["player_seed"]!));
    assert.equal(hex(player), vector["player"]);
    assert.equal(hex(signature), vector["player_signature"]);
  });
});

test("the signature of the node fits no other attempt, key or purpose", () => {
  const vector = vectors.attempts[1];
  const attempt = attemptOf(vector);
  const [key, signature] = [bytes(vector.node_key), bytes(vector.node_signature)];
  const flip = (value: Uint8Array) => Uint8Array.from(value, (byte, i) => (i === 0 ? byte ^ 1 : byte));
  const others: Attempt[] = [
    { ...attempt, net: flip(attempt.net) },
    { ...attempt, serverId: flip(attempt.serverId) },
    { ...attempt, clientNonce: flip(attempt.clientNonce) },
    { ...attempt, serverNonce: flip(attempt.serverNonce) },
    { ...attempt, channel: flip(attempt.channel) },
    { ...attempt, expires: attempt.expires + 1n },
  ];
  for (const other of others) assert.ok(!isSignedByNode(other, key, signature));
  assert.ok(!isSignedByNode(attempt, bytes(vector.player), signature));
  assert.ok(!isSignedByNode(attempt, bytes(vector.player), bytes(vector.player_signature)));
  assert.ok(!isSignedByNode(attempt, key, sign(new Uint8Array(32), bytes(vector.node_seed))));
});
