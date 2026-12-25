// CRUST-1, sections 3, 6 and 7, and CRUST-2, sections 3 to 5.
import assert from "node:assert/strict";
import { test } from "node:test";
import { type Cbor, decode, encode } from "../src/cbor.ts";
import { sha256 } from "../src/hash.ts";
import { type Result, Verifier } from "../src/verifier.ts";
import { DAY, D_MAX, type Fields, GEN, NET, NOW, delegation, inception, owner, record, wire, workingKey, workingSeed } from "./support.ts";

const text = (s: string) => new TextEncoder().encode(s);

/** Processes the records in order and compares the results. */
function expect(verifier: Verifier, ...steps: [Uint8Array, Result, bigint?][]) {
  steps.forEach(([bytes, result, now], i) => assert.equal(verifier.process(bytes, now ?? NOW), result, `step ${i}`));
}

function ready(...records: Uint8Array[]): Verifier {
  const verifier = new Verifier(NET);
  for (const r of [inception(), ...records]) assert.equal(verifier.process(r, NOW), "ok");
  return verifier;
}

/** Checks one record against a verifier that knows the identity and the delegation of `node`. */
const judge = (bytes: Uint8Array, now = NOW) => ready(delegation()).process(bytes, now);

function envelopes(result: Result, ...cases: Fields[]) {
  for (const c of cases) assert.equal(judge(record(c)), result, JSON.stringify(c, (_, v) => (typeof v === "bigint" ? `${v}` : v)));
}

test("an inception, a delegation and a record are accepted", () => {
  expect(new Verifier(NET), [inception(), "ok"], [delegation(), "ok"], [record(), "ok"], [inception(), "ok"], [delegation(), "ok"]);
});

test("step 1: size is checked before decoding", () => {
  assert.equal(judge(new Uint8Array(8193)), "too_large");
  assert.equal(judge(new Uint8Array(8192)), "bad_format");
});

test("step 2: malformed wire", () => {
  const [payload, sig] = decode(record()) as [Uint8Array, Uint8Array];
  const cases: Cbor[] = [[payload], [payload, sig, 0n], [payload, sig.subarray(1)], ["x", sig], [payload, null], 0n, new Map(),
    [new Uint8Array(0), sig], [Uint8Array.of(0xa0), sig], [Uint8Array.of(0x01), sig], [encode(new Map([["a", 1n]])), sig],
    [encode(new Map([[1n, 1n]])), sig], [encode(new Map([[0n, "1"]])), sig], [encode(new Map([[0n, -1n]])), sig]];
  for (const c of cases) assert.equal(judge(encode(c)), "bad_format");
  assert.equal(judge(new Uint8Array(0)), "bad_format");
});

test("step 3: the version precedes every other field", () => {
  for (const v of [0n, 2n, 2n ** 64n - 1n]) assert.equal(judge(wire(encode(new Map([[0n, v]])), workingSeed)), "unsupported_version");
});

test("step 4: every field is required", () => {
  for (let key = 1; key <= 10; key++) assert.equal(judge(record({ [key]: undefined })), "bad_format", `field ${key}`);
});

test("step 4: field rules", () => {
  envelopes("bad_format",
    { 1: new Uint8Array(7) }, { 1: "12345678" }, { 3: new Uint8Array(31) }, { 4: new Uint8Array(65) }, { 4: "" },
    { 5: 2n ** 53n }, { 5: -1n }, { 6: 2n ** 53n }, { 7: 0n }, { 7: null }, { 10: [] }, { 10: null });
  envelopes("ok", { 4: new Uint8Array(64) }, { 10: new Map([["a", 1n]]) });
});

test("step 4: record type", () => {
  envelopes("bad_format", ...["", "A", "1a", "-a", "a.", ".a", "a..b", "a_b", "a\n", "é", "a".repeat(65)].map((t) => ({ 2: t })), { 2: text("a") });
  envelopes("ok", ...["a", "a-", "a.-", "a.0", "id", "idx.a", "attest", "attest.a", "a".repeat(64)].map((t) => ({ 2: t })));
});

test("step 4: signer", () => {
  const gen = GEN;
  envelopes("bad_format", ...([[], [0n, 0n], [1n], [1n, "node"], [1n, "node", gen, 0n], [2n, "node", gen], [1n, "", gen], [1n, "Node", gen],
    [1n, "node\n", gen], [1n, "a".repeat(33), gen], [1n, "node", 9_007_199_254_741n], [1n, "node", -1n], [1n, text("node"), gen]] as Cbor[]).map((s) => ({ 8: s })), { 8: 0n });
});

test("step 4: must", () => {
  const names = (n: number) => Array.from({ length: n }, (_, i) => `c${i}`);
  envelopes("bad_format", { 9: names(17) }, { 9: ["a", "a"] }, { 9: [""] }, { 9: ["é".repeat(33)] }, { 9: [0n] }, { 9: "a" });
  envelopes("ok", { 9: names(16) }, { 9: ["é".repeat(32)] }, { 9: ["b", "a"] });
});

test("unknown fields and types do not matter", () => {
  envelopes("ok", { 11: null }, { 11: new Map([["x", -(2n ** 64n)]]) }, { 2: "x.y", 9: ["future"] });
});

test("step 5: undefined identity types", () => {
  envelopes("unsupported_version", { 2: "id.rotate" }, { 2: "id.x", 10: new Map([[0n, new Uint8Array(5000)]]) });
});

test("step 5: size limits", () => {
  const sized = (type: string, size: number) => {
    const build = (n: number) => record({ 2: type, 10: new Map([[0n, new Uint8Array(n)]]) });
    const result = build(size - (build(1000).length - 1000));
    assert.equal(result.length, size);
    return result;
  };
  for (const [type, limit] of [["server.announce", 2048], ["hub.announce", 2048], ["relay.announce", 2048], ["attest.a", 2048],
    ["list.head", 2048], ["list.entry", 2048], ["advisory", 4096]] as const) {
    assert.equal(judge(sized(type, limit)), "ok", type);
    assert.equal(judge(sized(type, limit + 1)), "too_large", type);
  }
  assert.equal(judge(sized("server.profile", 8192)), "ok");
  assert.equal(judge(sized("attest", 8192)), "ok");
  assert.equal(judge(inception({ 11: new Uint8Array(400) })), "too_large");
  assert.equal(judge(delegation({}, { 11: new Uint8Array(400) })), "too_large");
});

test("step 5: lifetime", () => {
  for (const [type, ttl] of [["server.announce", 900_000n], ["server.profile", 30n * DAY], ["hub.announce", DAY], ["relay.announce", DAY],
    ["attest.a", 365n * DAY], ["list.head", 365n * DAY], ["list.entry", 365n * DAY], ["advisory", 365n * DAY], ["other", 365n * DAY]] as const) {
    envelopes("ok", { 2: type, 6: NOW + ttl }, { 2: type, 6: NOW + 1n });
    envelopes("bad_format", { 2: type, 6: NOW + ttl + 1n }, { 2: type, 6: NOW }, { 2: type, 6: NOW - 1n });
  }
});

test("step 5: the root key signs only identity records", () => {
  assert.equal(judge(record({ 8: [0n] }, owner.rootSeed)), "bad_format");
});

test("step 5: deletion records", () => {
  envelopes("ok", { 7: true, 6: NOW + 900_000n }, { 7: true, 2: "other" });
  envelopes("bad_format", { 7: true }, { 7: true, 2: "attest.a" }, { 7: true, 6: NOW + 900_000n, 10: new Map([[0n, 0n]]) });
});

test("step 6: network", () => {
  const other = new Uint8Array(8);
  envelopes("wrong_network", { 1: other });
  expect(new Verifier(NET), [inception({ 1: other }), "wrong_network"], [delegation({}, { 1: other }), "wrong_network"]);
});

test("step 7: chain", () => {
  expect(new Verifier(NET), [record(), "bad_chain"], [delegation(), "bad_chain"]);
  expect(ready(), [record(), "bad_chain"]);
  envelopes("bad_chain", { 8: [1n, "other", GEN] }, { 8: [1n, "node", GEN - 1n] }, { 8: [1n, "node", GEN + 1n] }, { 3: new Uint8Array(32) });
  expect(ready(delegation({ 2: ["endpoint"] })), [record(), "bad_chain"]);
  expect(ready(delegation({ 1: null, 2: [] })), [record(), "bad_chain"]);
});

test("step 7: signing time lies within the delegation", () => {
  const verifier = () => ready(delegation({ 3: GEN + 1n, 4: GEN + 10n }));
  const at = (ts: bigint) => record({ 5: ts, 6: ts + 60_000n });
  expect(verifier(), [at(NOW + 999n), "bad_chain"], [at(NOW + 1000n), "ok"], [at(NOW + 10_000n), "ok"], [at(NOW + 10_001n), "bad_chain"]);
});

test("step 7: a key of an unknown algorithm", () => {
  expect(ready(delegation({ 1: Uint8Array.of(2, 0) })), [record(), "unsupported_version"]);
});

test("step 8: signature", () => {
  assert.equal(judge(record({}, owner.rootSeed)), "bad_signature");
  expect(new Verifier(NET), [inception({}, {}, workingSeed), "bad_signature"], [delegation(), "bad_chain"]);
  expect(ready(), [delegation({}, {}, workingSeed), "bad_signature"], [record(), "bad_chain"]);
});

test("step 9: clock", () => {
  envelopes("ok", { 5: NOW + 300_000n, 6: NOW + 300_001n });
  envelopes("future_ts", { 5: NOW + 300_001n, 6: NOW + 300_002n });
  assert.equal(judge(record(), NOW + 59_999n), "ok");
  assert.equal(judge(record(), NOW + 60_000n), "expired");
  const long = record({ 2: "server.profile", 6: NOW + DAY });
  assert.equal(judge(long, NOW + 1_000_000n), "ok");
  assert.equal(judge(long, NOW + 1_000_001n), "expired");
});

test("inception: exact fields", () => {
  const cases: [Fields, Fields][] = [
    [{ 3: owner.serverId }, {}], [{ 4: Uint8Array.of(0) }, {}], [{ 5: 1n }, {}], [{ 6: 1n }, {}], [{ 7: true }, {}],
    [{ 8: [1n, "node", 0n] }, {}], [{ 9: ["a"] }, {}], [{ 11: 0n }, {}], [{ 10: new Map() }, {}], [{ 10: new Map([["a", 0n]]) }, {}],
    [{}, { 0: undefined }], [{}, { 0: owner.rootPub.subarray(1) }], [{}, { 1: 2n ** 32n }], [{}, { 1: null }], [{}, { 2: new Uint8Array(31) }], [{}, { 3: 0n }],
  ];
  for (const [e, b] of cases) assert.equal(new Verifier(NET).process(inception(e, b), NOW), "bad_format");
  assert.equal(new Verifier(NET).process(inception({}, { 1: 2n ** 32n - 1n }), NOW), "ok");
});

test("inception: unknown root algorithm", () => {
  assert.equal(new Verifier(NET).process(inception({}, { 0: new Uint8Array(33).fill(2) }), NOW), "unsupported_version");
});

test("delegation: envelope rules", () => {
  for (const e of [{ 4: new Uint8Array(0) }, { 4: text("Node") }, { 4: text("a".repeat(33)) }, { 4: Uint8Array.of(0xff) }, { 6: (GEN + 1000n) * 1000n + 1n },
    { 7: true }, { 8: [1n, "node", GEN] }, { 9: ["a"] }]) expect(ready(), [delegation({}, e), "bad_format"]);
  expect(ready(), [delegation({}, { 11: 0n }), "ok"]);
});

test("delegation: body rules", () => {
  const names = (n: number) => Array.from({ length: n }, (_, i) => `c${i}`);
  const invalid: Fields[] = [
    { 0: undefined }, { 1: undefined }, { 2: undefined }, { 3: undefined }, { 4: undefined }, { 0: 9_007_199_254_741n }, { 0: -1n },
    { 3: GEN + 1001n }, { 4: GEN + D_MAX + 1n }, { 1: Uint8Array.of(2) }, { 1: new Uint8Array(0) }, { 1: new Uint8Array(129).fill(2) },
    { 1: workingKey.subarray(0, 32) }, { 1: Uint8Array.of(...workingKey, 0) }, { 1: false }, { 1: null },
    { 2: names(33) }, { 2: ["a", "a"] }, { 2: [""] }, { 2: ["a".repeat(65)] }, { 2: [0n] }, { 2: null },
  ];
  for (const b of invalid) expect(ready(), [delegation(b), "bad_format"]);
  expect(ready(), [delegation({}, { 10: new Map([["a", 0n]]) }), "bad_format"]);
  for (const b of [{ 4: GEN + D_MAX }, { 3: 0n }, { 3: GEN + 1000n }, { 1: new Uint8Array(128).fill(2) }, { 1: new Uint8Array(33).fill(1) },
    { 1: null, 2: [] }, { 2: [] }, { 2: names(32) }, { 5: "new" }] as Fields[]) expect(ready(), [delegation(b), "ok"]);
});

test("delegation: clock", () => {
  expect(ready(), [delegation({}, { 5: NOW + 300_000n }), "ok"]);
  expect(ready(), [delegation({}, { 5: NOW + 300_001n }), "future_ts"]);
  expect(ready(), [delegation({ 0: GEN + 300n }), "ok"]);
  expect(ready(), [delegation({ 0: GEN + 301n }), "future_ts"]);
  const limit = (GEN + D_MAX) * 1000n;
  expect(ready(), [delegation(), "ok", limit]);
  expect(ready(), [delegation(), "expired", limit + 1n]);
});

test("delegation: a greater generation replaces the current one, even with the same key", () => {
  const newer = delegation({ 0: GEN + 1n });
  expect(ready(delegation(), newer), [record(), "bad_chain"], [record({ 8: [1n, "node", GEN + 1n] }), "ok"], [delegation(), "stale"], [newer, "ok"]);
});

test("delegation: slots are independent", () => {
  const b = delegation({ 0: GEN + 1n }, { 4: text("b") });
  expect(ready(delegation(), b), [record(), "ok"], [record({ 8: [1n, "b", GEN + 1n] }), "ok"]);
});

test("delegation: two of one generation are a dispute until a newer one arrives", () => {
  const other = delegation({ 2: ["announce", "token"] });
  expect(ready(delegation()), [other, "disputed"], [record(), "disputed"], [record({ 8: [1n, "node", GEN - 1n] }), "disputed"],
    [delegation({ 0: GEN + 1n }), "ok"], [record({ 8: [1n, "node", GEN + 1n] }), "ok"]);
});

test("delegation: a disputed one is known when it returns", () => {
  const other = delegation({ 2: ["announce", "token"] });
  expect(ready(delegation()), [other, "disputed"], [other, "ok"], [delegation(), "ok"], [record(), "disputed"]);
});

test("delegation: a dispute keeps the two lowest record hashes, whatever the order", () => {
  const hashOf = (bytes: Uint8Array) => Buffer.from(sha256((decode(bytes) as [Uint8Array])[0]));
  const [low, middle, high] = [["a"], ["b"], ["c"]].map((caps) => delegation({ 2: caps }))
    .sort((a, b) => Buffer.compare(hashOf(a), hashOf(b))) as [Uint8Array, Uint8Array, Uint8Array];
  for (const [first, second, third] of [[low, middle, high], [high, low, middle], [middle, high, low]] as const) {
    expect(ready(first), [second, "disputed"], [third, "disputed"], [high, "disputed"], [middle, "ok"], [low, "ok"], [high, "disputed"]);
  }
});

test("step 5: an undefined identity type precedes the rule about an empty must", () => {
  envelopes("unsupported_version", { 2: "id.rotate", 9: ["a"] });
});

test("delegation: a refused one leaves no trace", () => {
  expect(ready(delegation()), [delegation({ 0: GEN + 301n }), "future_ts"], [record(), "ok"]);
});

test("the clock of a verifier does not go back", () => {
  const verifier = ready();
  assert.throws(() => verifier.process(delegation(), NOW - 1n), RangeError);
});

test("the results do not depend on unused bytes around the input", () => {
  const bytes = record();
  const padded = new Uint8Array(bytes.length + 10);
  padded.set(bytes, 5);
  assert.equal(judge(padded.subarray(5, 5 + bytes.length)), "ok");
});
