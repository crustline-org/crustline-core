// CRUST-5, section 4 and the player's side of section 6.
import { randomBytes } from "node:crypto";
import { type Cbor, InvalidCbor, decode, encode } from "../../verifier-ts/src/cbor.ts";
import { Refusal, type ResultCode } from "../../verifier-ts/src/record.ts";
import { Verifier } from "../../verifier-ts/src/verifier.ts";
import { type Attempt, isSignedByNode, playerSeed, signAsPlayer } from "./attempt.ts";
import { Connection } from "./connection.ts";

const SLOT = "node";
const CAPABILITY = "endpoint";
const TIMEOUT = 10_000;

/** The server to sign in to, and what is already known about it. */
export interface Target {
  net: Uint8Array;
  serverId: Uint8Array;
  /** Identity records from Hubs or an earlier visit. They reveal a server that shows an outdated key. */
  known: Uint8Array[];
}

export interface SignedIn {
  /** The key by which this server knows the player. */
  player: Uint8Array;
  isNew: boolean;
  /** Everybody in the test room. */
  present: Uint8Array[];
  /** The identity records that the server showed. Keep them for the next visit. */
  identity: Uint8Array[];
}

/** The other end could not prove that it is the wanted server. */
export class Impostor extends Error {
  /** The result code of its identity records, or `proof` if its signature does not fit this connection. */
  readonly reason: ResultCode | "proof";

  constructor(reason: ResultCode | "proof") {
    super(
      reason === "proof"
        ? "the server cannot prove that this connection is its own"
        : `this is not the expected server: ${reason}`,
    );
    this.reason = reason;
  }
}

/** Signs in at one address. `secret` is the account secret of the player. */
export async function signIn(
  host: string, port: number, target: Target, secret: Uint8Array, { timeout = TIMEOUT } = {},
): Promise<SignedIn> {
  const signal = AbortSignal.timeout(timeout);
  let connection: Connection | undefined;
  try {
    connection = await Connection.open(host, port, signal);
    const { attempt, identity } = await begin(connection, target, signal);
    const signed = signAsPlayer(attempt, playerSeed(secret, target.serverId));
    const { isNew, present } = await finish(connection, attempt, signed, signal);
    return { player: signed.player, isNew, present, identity };
  } catch (error) {
    if (signal.aborted) throw new Error("the server does not answer", { cause: error });
    throw error;
  } finally {
    connection?.close();
  }
}

/** Returns only if the connection ends at the wanted server. */
export async function begin(
  connection: Connection, target: Target, signal?: AbortSignal,
): Promise<{ attempt: Attempt; identity: Uint8Array[] }> {
  const clientNonce = Uint8Array.from(randomBytes(32));
  const answer = await connection.post("/crustline/v1/join/begin", encode([clientNonce]), signal);
  const [serverNonce, expires, identity, signature] = fields(answer);
  require(isBytes(serverNonce, 32) && typeof expires === "bigint" && expires >= 0n);
  require(isListOf(identity, isAnyBytes) && isBytes(signature, 64));

  const { net, serverId } = target;
  const attempt = { net, serverId, clientNonce, serverNonce, channel: connection.channel, expires };
  if (!isSignedByNode(attempt, nodeKey(target, identity), signature)) throw new Impostor("proof");
  return { attempt, identity };
}

export async function finish(
  connection: Connection, attempt: Attempt, { player, signature }: { player: Uint8Array; signature: Uint8Array },
  signal?: AbortSignal,
): Promise<{ isNew: boolean; present: Uint8Array[] }> {
  const request = encode([attempt.serverNonce, player, signature]);
  const [isNew, present] = fields(await connection.post("/crustline/v1/join/finish", request, signal));
  require(typeof isNew === "boolean" && isListOf(present, (item) => isBytes(item, 32)));
  return { isNew, present };
}

/** Steps 1 to 3 of section 4. */
function nodeKey(target: Target, shown: Uint8Array[]): Uint8Array {
  const verifier = new Verifier(target.net);
  const now = BigInt(Date.now());
  // Some of these may have expired.
  for (const wire of target.known) verifier.process(wire, now);
  for (const wire of shown) {
    const result = verifier.process(wire, now);
    if (result !== "ok") throw new Impostor(result);
  }
  try {
    return verifier.workingKey(target.serverId, SLOT, CAPABILITY, now);
  } catch (error) {
    throw error instanceof Refusal ? new Impostor(error.code) : error;
  }
}

/** The values of a map with the keys 0, 1, 2 and so on. A missing one is `undefined`. */
function fields(answer: Uint8Array): (Cbor | undefined)[] {
  let value: Cbor;
  try {
    value = decode(answer);
  } catch (error) {
    if (error instanceof InvalidCbor) throw new Error(MALFORMED, { cause: error });
    throw error;
  }
  require(value instanceof Map);
  const map = value as Map<unknown, Cbor>;
  return [0n, 1n, 2n, 3n].map((key) => map.get(key));
}

const MALFORMED = "the answer of the server is malformed";

function require(condition: boolean): asserts condition {
  if (!condition) throw new Error(MALFORMED);
}

function isAnyBytes(value: Cbor | undefined): value is Uint8Array {
  return value instanceof Uint8Array;
}

function isBytes(value: Cbor | undefined, length: number): value is Uint8Array {
  return isAnyBytes(value) && value.length === length;
}

function isListOf<T extends Cbor>(value: Cbor | undefined, check: (item: Cbor) => item is T): value is T[] {
  return Array.isArray(value) && value.every(check);
}
