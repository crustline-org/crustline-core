// Check K-4 of the roadmap, against a real node.
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import http2 from "node:http2";
import tls from "node:tls";
import { type TestContext, test } from "node:test";
import { type Cbor, encode } from "../../verifier-ts/src/cbor.ts";
import { sign } from "../../verifier-ts/src/ed25519.ts";
import { decodePhrase } from "../../verifier-ts/src/identity.ts";
import { signAsPlayer, playerSeed } from "../src/attempt.ts";
import { Connection } from "../src/connection.ts";
import { Impostor, type Target, begin, finish, signIn } from "../src/sign-in.ts";
import {
  Installation, NET, listen, makeCertificate, phraseIn, pretendedKey, run, startHub, temporaryFolder,
} from "./support.ts";

const HOST = "127.0.0.1";
const secret = () => Uint8Array.from(randomBytes(32));
const targetOf = ({ serverId }: Installation, known: Uint8Array[] = []): Target => ({
  net: Buffer.from(NET, "hex"), serverId: Buffer.from(serverId, "hex"), known,
});
const isImpostor = (reason: string) => (error: unknown) => error instanceof Impostor && error.reason === reason;

async function open(t: TestContext, port: number): Promise<Connection> {
  const connection = await Connection.open(HOST, port);
  t.after(() => connection.close());
  return connection;
}

/** Repeats something that fails at first, for at most 10 seconds. */
async function until<T>(action: () => T): Promise<T> {
  for (const deadline = Date.now() + 10_000; ; ) {
    try {
      return action();
    } catch (error) {
      if (Date.now() > deadline) throw error;
      await new Promise((resolve) => setTimeout(resolve, 200));
    }
  }
}

/** A TLS server that answers every request by the function and counts them. */
async function serve(
  t: TestContext, options: tls.TlsOptions, answer: (path: string, body: Uint8Array) => Promise<Uint8Array> | Uint8Array,
): Promise<{ port: number; paths: string[] }> {
  const paths: string[] = [];
  const server = http2.createSecureServer({ ...makeCertificate(), ...options });
  const sessions = new Set<http2.ServerHttp2Session>();
  server.on("session", (session) => sessions.add(session));
  server.on("stream", async (stream, headers) => {
    const path = headers[":path"]!;
    paths.push(path);
    const body = Buffer.concat(await stream.toArray());
    stream.respond({ ":status": 200 });
    stream.end(await answer(path, body));
  });
  t.after(() => {
    server.close();
    for (const session of sessions) session.destroy();
  });
  return { port: await listen(server), paths };
}

test("a player signs in and is recognized, also after the node was restarted with a new certificate", async (t) => {
  const server = new Installation(t);
  const player = secret();
  const first = await server.start(t);
  const welcome = await signIn(HOST, first.port, targetOf(server), player);
  assert.equal(welcome.isNew, true);
  assert.deepEqual(welcome.present, [welcome.player]);
  assert.equal(welcome.identity.length, 2);
  const other = await signIn(HOST, first.port, targetOf(server), secret());
  assert.equal(other.isNew, true);
  assert.notDeepEqual(other.player, welcome.player);
  const before = (await open(t, first.port)).channel;
  await first.stop();

  const second = await server.start(t);
  assert.notDeepEqual((await open(t, second.port)).channel, before);
  const again = await signIn(HOST, second.port, targetOf(server, welcome.identity), player);
  assert.equal(again.isNew, false);
  assert.deepEqual(again.player, welcome.player);
});

test("the node recognizes a player of the Rust client", async (t) => {
  const [server, hub, folder] = [new Installation(t), await startHub(t), temporaryFolder(t)];
  const { port } = await server.start(t, hub);
  const phrase = phraseIn(run("crustline", folder, ["create-player", "--network", NET]));
  const join = () => run("crustline", folder, ["join", "--hub", hub, "--allow-network", "127.0.0.0/8", server.serverId]);
  // The node publishes its address to the Hub soon after its start.
  const greeting = await until(join);
  const [, key] = /^Welcome, player ([0-9a-f]{16})/m.exec(greeting)!;
  const joined = await signIn(HOST, port, targetOf(server), decodePhrase(phrase));
  assert.equal(joined.isNew, false);
  assert.equal(Buffer.from(joined.player).toString("hex").slice(0, 16), key);
  assert.match(join(), /^Welcome back, player /m);
});

test("the node recognizes a player who was restored from the phrase on another computer", async (t) => {
  const [server, hub, old, fresh] = [new Installation(t), await startHub(t), temporaryFolder(t), temporaryFolder(t)];
  await server.start(t, hub);
  const join = (folder: string) =>
    run("crustline", folder, ["join", "--hub", hub, "--allow-network", "127.0.0.0/8", server.serverId]);
  const phrase = phraseIn(run("crustline", old, ["create-player", "--network", NET]));
  // The node publishes its address to the Hub soon after its start.
  const [, key] = /^Welcome, player ([0-9a-f]{16})/m.exec(await until(() => join(old)))!;
  run("crustline", fresh, ["restore-player", "--network", NET], `${phrase}\n`);
  const [, restored] = /^Welcome back, player ([0-9a-f]{16})/m.exec(join(fresh))!;
  assert.equal(restored, key);
});

test("an intermediary with its own certificate is noticed before the player signs", async (t) => {
  const server = new Installation(t);
  const { port } = await server.start(t);
  const behind = await open(t, port);
  const intermediary = await serve(t, {}, async (path, body) => behind.post(path, body));
  await assert.rejects(signIn(HOST, intermediary.port, targetOf(server), secret()), isImpostor("proof"));
  assert.deepEqual(intermediary.paths, ["/crustline/v1/join/begin"]);
});

test("a copy of the certificate without its key does not get through the handshake", async (t) => {
  const server = new Installation(t);
  const { port } = await server.start(t);
  const { certificate } = await open(t, port);
  const cert = `-----BEGIN CERTIFICATE-----\n${Buffer.from(certificate).toString("base64")}\n-----END CERTIFICATE-----\n`;
  const thief = await serve(t, { cert, key: pretendedKey(certificate) }, () => new Uint8Array());
  await assert.rejects(signIn(HOST, thief.port, targetOf(server), secret()), { code: "ERR_SSL_PROVIDER_SIGNATURE_FAILURE" });
  assert.deepEqual(thief.paths, []);
});

test("another server at the address is noticed", async (t) => {
  const [wanted, other] = [new Installation(t), new Installation(t)];
  const { port } = await other.start(t);
  await assert.rejects(signIn(HOST, port, targetOf(wanted), secret()), isImpostor("bad_chain"));
});

test("a replaced working key is refused by a player who knows the new one", async (t) => {
  const old = new Installation(t);
  // The generation is a time in seconds, and the new one has to be greater.
  await new Promise((resolve) => setTimeout(resolve, 1100));
  const restored = new Installation(t, old.phrase);
  assert.equal(restored.serverId, old.serverId);
  const [oldNode, newNode] = [await old.start(t), await restored.start(t)];
  const { identity } = await signIn(HOST, newNode.port, targetOf(restored), secret());
  await assert.rejects(signIn(HOST, oldNode.port, targetOf(old, identity), secret()), isImpostor("stale"));
  // Without that knowledge the old key still works, as CRUST-5, section 8, says.
  assert.equal((await signIn(HOST, oldNode.port, targetOf(old), secret())).isNew, true);
});

test("the node accepts each attempt once and only with the right signature", async (t) => {
  const server = new Installation(t);
  const { port } = await server.start(t);
  const target = targetOf(server);
  const seed = playerSeed(secret(), target.serverId);
  const connection = await open(t, port);

  const { attempt } = await begin(connection, target);
  const signed = signAsPlayer(attempt, seed);
  assert.equal((await finish(connection, attempt, signed)).isNew, true);
  await assert.rejects(finish(connection, attempt, signed), /refused.*unknown, used or too old/);

  const next = (await begin(connection, target)).attempt;
  await assert.rejects(finish(connection, next, signed), /refused.*signature is wrong/);
  await assert.rejects(finish(connection, next, signAsPlayer(next, seed)), /refused.*unknown, used or too old/);

  const wrongLabel = (await begin(connection, target)).attempt;
  const signature = sign(randomBytes(32), seed);
  await assert.rejects(finish(connection, wrongLabel, { player: signed.player, signature }), /refused/);
});

test("a server without TLS 1.3 is refused", async (t) => {
  const old = await serve(t, { maxVersion: "TLSv1.2" }, () => new Uint8Array());
  await assert.rejects(Connection.open(HOST, old.port), { code: "ERR_SSL_TLSV1_ALERT_PROTOCOL_VERSION" });
});

test("a server without HTTP/2 is refused", async (t) => {
  const server = tls.createServer(makeCertificate());
  t.after(() => server.close());
  await assert.rejects(Connection.open(HOST, await listen(server)), /does not offer HTTP\/2/);
});

test("a server that does not answer is given up", async (t) => {
  const silent = await serve(t, {}, () => new Promise<Uint8Array>(() => {}));
  await assert.rejects(signIn(HOST, silent.port, targetOf(new Installation(t)), secret(), { timeout: 300 }), /does not answer/);
});

test("malformed and oversized answers are refused", async (t) => {
  const target = targetOf(new Installation(t));
  const fields = (...values: Cbor[]) => encode(new Map(values.map((value, key) => [BigInt(key), value])));
  const nonce = new Uint8Array(32);
  const signature = new Uint8Array(64);
  const answers = [
    new Uint8Array(), Uint8Array.of(0x80), fields(), fields(nonce, 1n, []), fields(nonce, -1n, [], signature),
    fields(nonce, 1n, [1n], signature), fields(nonce.slice(1), 1n, [], signature), fields(nonce, 1n, [], nonce),
  ];
  for (const answer of answers) {
    const server = await serve(t, {}, () => answer);
    await assert.rejects(signIn(HOST, server.port, target, secret()), /malformed/);
  }
  const large = await serve(t, {}, () => new Uint8Array(65 * 1024));
  await assert.rejects(signIn(HOST, large.port, target, secret()), /too long/);
});
