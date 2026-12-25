// The published vectors of docs/spec/vectors.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { InvalidCbor, decode, encode } from "../src/cbor.ts";
import { verify } from "../src/ed25519.ts";
import { InvalidPhrase, decodePhrase, deriveIdentity } from "../src/identity.ts";
import { Refusal } from "../src/record.ts";
import { Verifier } from "../src/verifier.ts";

const load = (name: string) => JSON.parse(readFileSync(new URL(`../../docs/spec/vectors/${name}`, import.meta.url), "utf8"));
const bytes = (hex: string) => Uint8Array.from(Buffer.from(hex, "hex"));
const hex = (value: Uint8Array) => Buffer.from(value).toString("hex");

for (const { name, cbor, valid } of load("cbor.json")) {
  test(`cbor.json: ${name}`, () => {
    if (valid) assert.equal(hex(encode(decode(bytes(cbor)))), cbor);
    else assert.throws(() => decode(bytes(cbor)), InvalidCbor);
  });
}

for (const { name, public_key, message, signature, valid } of load("ed25519.json")) {
  test(`ed25519.json: ${name}`, () => assert.equal(verify(bytes(signature), bytes(message), bytes(public_key)), valid));
}

const identity = load("identity.json");

identity.valid.forEach((expected: Record<string, string> & { idx: number }, i: number) => {
  test(`identity.json: derivation ${i}`, () => {
    const entropy = decodePhrase(expected["phrase"]!);
    const derived = deriveIdentity(entropy, expected.idx, bytes(expected["net"]!));
    const actual = {
      entropy: hex(entropy),
      root_seed: hex(derived.rootSeed),
      root_pub: hex(derived.rootPub),
      next_root_seed: hex(derived.nextRootSeed),
      next_root_pub: hex(derived.nextRootPub),
      inception_payload: hex(derived.inceptionPayload),
      server_id: hex(derived.serverId),
      inception_wire: hex(derived.inceptionWire),
    };
    const { phrase: _phrase, idx: _idx, net: _net, ...values } = expected;
    assert.deepEqual(actual, values);
  });
});

for (const { name, phrase, entropy } of identity.accepted_input) {
  test(`identity.json: accepts ${name}`, () => assert.equal(hex(decodePhrase(phrase)), entropy));
}

for (const { name, phrase } of identity.rejected_input) {
  test(`identity.json: refuses ${name}`, () => assert.throws(() => decodePhrase(phrase), InvalidPhrase));
}

for (const { name, net, now, steps } of load("records.json")) {
  test(`records.json: ${name}`, () => {
    const verifier = new Verifier(bytes(net));
    const results = steps.map((step: { wire: string; now?: number }) => verifier.process(bytes(step.wire), BigInt(step.now ?? now)));
    assert.deepEqual(results, steps.map((step: { result: string }) => step.result));
  });
}

for (const { name, net, server_id, now, known, shown, result, key } of load("join.json").node_keys) {
  test(`join.json: key of the node: ${name}`, () => {
    const verifier = new Verifier(bytes(net));
    for (const wire of known) verifier.process(bytes(wire), BigInt(now));
    const refused = shown.map((wire: string) => verifier.process(bytes(wire), BigInt(now))).find((code: string) => code !== "ok");
    if (refused !== undefined) return assert.equal(refused, result);
    const find = () => verifier.workingKey(bytes(server_id), "node", "endpoint", BigInt(now));
    if (result === "ok") assert.equal(hex(find()), key);
    else assert.throws(find, (error) => error instanceof Refusal && error.code === result);
  });
}
