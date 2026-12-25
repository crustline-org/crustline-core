// The envelope of CRUST-1, section 3, the record types of section 6, and steps 1 to 5 of section 7.
import { type Cbor, type CborMap, InvalidCbor, concat, decode, isUint } from "./cbor.ts";
import { sha256 } from "./hash.ts";

/** A result code of the specification. Steps throw it as a `Refusal`. */
export type ResultCode =
  | "too_large" | "bad_format" | "unsupported_version" | "wrong_network" | "bad_chain"
  | "disputed" | "bad_signature" | "future_ts" | "expired" | "stale";

export class Refusal extends Error {
  readonly code: ResultCode;

  constructor(code: ResultCode) {
    super(code);
    this.code = code;
  }
}

/** Refuses with `code` unless the condition holds. */
export function refuseUnless(condition: boolean, code: ResultCode): asserts condition {
  if (!condition) throw new Refusal(code);
}

/** `null` stands for the root key of the subject. */
export type Signer = { slot: string; gen: bigint } | null;

export interface SignedRecord {
  net: Uint8Array;
  type: string;
  subject: Uint8Array;
  tag: Uint8Array;
  ts: bigint;
  expires: bigint;
  del: boolean;
  signer: Signer;
  must: string[];
  body: CborMap;
  hasUnknownFields: boolean;
  payload: Uint8Array;
  hash: Uint8Array;
  signature: Uint8Array;
}

export interface InceptionBody {
  rootPub: Uint8Array;
}

export interface DelegationBody {
  slot: string;
  gen: bigint;
  key: Uint8Array | null;
  caps: string[];
  notBefore: bigint;
  notAfter: bigint;
}

export type ParsedRecord =
  | { kind: "inception"; record: SignedRecord; inception: InceptionBody }
  | { kind: "delegation"; record: SignedRecord; delegation: DelegationBody }
  | { kind: "other"; record: SignedRecord };

/** The longest time from the issue of a delegation to its end, in seconds. */
export const D_MAX = 34_560_000n;

const MAX_WIRE_SIZE = 8192;
const MAX_TIME_MS = 2n ** 53n - 1n;
const MAX_TIME_S = 9_007_199_254_740n;
const MINUTE = 60_000n;
const DAY = 86_400_000n;

const TYPE = /^[a-z][a-z0-9-]*(\.[a-z0-9-]+)*$/;
const SLOT = /^[a-z0-9-]{1,32}$/;
const SIGNATURE_LABEL = new TextEncoder().encode("crustline/v1/record\0");

interface TypeLimits {
  size: number;
  ttl: bigint;
}

const IDENTITY_SIZE = 512;
const OTHER_TYPES: TypeLimits = { size: 8192, ttl: 365n * DAY };
const ATTESTATIONS: TypeLimits = { size: 2048, ttl: 365n * DAY };
const NAMED_TYPES = new Map<string, TypeLimits>([
  ["server.profile", { size: 8192, ttl: 30n * DAY }],
  ["server.announce", { size: 2048, ttl: 15n * MINUTE }],
  ["hub.announce", { size: 2048, ttl: DAY }],
  ["relay.announce", { size: 2048, ttl: DAY }],
  ["list.head", { size: 2048, ttl: 365n * DAY }],
  ["list.entry", { size: 2048, ttl: 365n * DAY }],
  ["advisory", { size: 4096, ttl: 365n * DAY }],
]);

export function signingMessage(hash: Uint8Array): Uint8Array {
  return concat(SIGNATURE_LABEL, hash);
}

/** Performs steps 1 to 5 and throws a `Refusal` at the first failure. */
export function parseRecord(wire: Uint8Array): ParsedRecord {
  // Step 1
  refuseUnless(wire.length <= MAX_WIRE_SIZE, "too_large");

  // Step 2
  const envelope = decodeOrRefuse(wire);
  refuseUnless(Array.isArray(envelope) && envelope.length === 2, "bad_format");
  const [payload, signature] = envelope;
  refuseUnless(payload instanceof Uint8Array && isBytes(signature, 64), "bad_format");
  const fields = decodeOrRefuse(payload);
  refuseUnless(fields instanceof Map, "bad_format");
  const version = (fields as Map<unknown, Cbor>).get(0n);
  refuseUnless(isUint(version), "bad_format");

  // Step 3
  refuseUnless(version === 1n, "unsupported_version");

  // Step 4. Key 0 is an integer, so by rule 3 of the profile every key is.
  const record = readFields(fields as Map<bigint, Cbor>, payload, signature);

  // Step 5
  if (record.type.startsWith("id.")) {
    refuseUnless(record.type === "id.inception" || record.type === "id.delegation", "unsupported_version");
    refuseUnless(wire.length <= IDENTITY_SIZE, "too_large");
    return record.type === "id.inception"
      ? { kind: "inception", record, inception: readInception(record) }
      : { kind: "delegation", record, delegation: readDelegation(record) };
  }
  const own = NAMED_TYPES.get(record.type) ?? (record.type.startsWith("attest.") ? ATTESTATIONS : undefined);
  const limits = own ?? OTHER_TYPES;
  refuseUnless(wire.length <= limits.size, "too_large");
  refuseUnless(record.signer !== null, "bad_format");
  const lifetime = record.expires - record.ts;
  refuseUnless(lifetime > 0n && lifetime <= limits.ttl, "bad_format");
  if (record.del) {
    refuseUnless(record.body.size === 0, "bad_format");
    refuseUnless(own === undefined || lifetime === own.ttl, "bad_format");
  }
  return { kind: "other", record };
}

function decodeOrRefuse(bytes: Uint8Array): Cbor {
  try {
    return decode(bytes);
  } catch (error) {
    if (error instanceof InvalidCbor) throw new Refusal("bad_format");
    throw error;
  }
}

function readFields(fields: Map<bigint, Cbor>, payload: Uint8Array, signature: Uint8Array): SignedRecord {
  const [net, type, subject, tag, ts, expires, del, signer, must, body] =
    [1n, 2n, 3n, 4n, 5n, 6n, 7n, 8n, 9n, 10n].map((key) => fields.get(key));

  refuseUnless(isBytes(net, 8), "bad_format");
  refuseUnless(typeof type === "string" && type.length <= 64 && TYPE.test(type), "bad_format");
  refuseUnless(isBytes(subject, 32), "bad_format");
  refuseUnless(tag instanceof Uint8Array && tag.length <= 64, "bad_format");
  refuseUnless(isUintUpTo(ts, MAX_TIME_MS), "bad_format");
  refuseUnless(isUintUpTo(expires, MAX_TIME_MS), "bad_format");
  refuseUnless(typeof del === "boolean", "bad_format");
  refuseUnless(isNameList(must, 16), "bad_format");
  refuseUnless(body instanceof Map, "bad_format");

  return {
    net, type, subject, tag, ts, expires, del, signer: readSigner(signer), must, body,
    hasUnknownFields: fields.size > 11,
    payload, hash: sha256(payload), signature,
  };
}

function readSigner(value: Cbor | undefined): Signer {
  refuseUnless(Array.isArray(value), "bad_format");
  if (value.length === 1 && value[0] === 0n) return null;
  const [kind, slot, gen] = value;
  refuseUnless(value.length === 3 && kind === 1n, "bad_format");
  refuseUnless(typeof slot === "string" && SLOT.test(slot), "bad_format");
  refuseUnless(isUintUpTo(gen, MAX_TIME_S), "bad_format");
  return { slot, gen };
}

/** CRUST-2, section 3. */
function readInception(record: SignedRecord): InceptionBody {
  const fixed = isZero(record.subject) && record.tag.length === 0 && record.ts === 0n && record.expires === 0n;
  refuseUnless(fixed && !record.hasUnknownFields, "bad_format");
  requireIdentityEnvelope(record);

  const body = record.body as Map<unknown, Cbor>;
  const rootPub = body.get(0n);
  refuseUnless(body.size === 3 && isBytes(rootPub, 33), "bad_format");
  refuseUnless(isUintUpTo(body.get(1n), 2n ** 32n - 1n) && isBytes(body.get(2n), 32), "bad_format");
  return { rootPub };
}

/** CRUST-2, section 4. */
function readDelegation(record: SignedRecord): DelegationBody {
  requireIdentityEnvelope(record);
  const slot = Buffer.from(record.tag).toString("latin1");
  refuseUnless(SLOT.test(slot), "bad_format");

  const body = record.body as Map<unknown, Cbor>;
  const [gen, key, caps, notBefore, notAfter] = [0n, 1n, 2n, 3n, 4n].map((k) => body.get(k));
  refuseUnless(isUintUpTo(gen, MAX_TIME_S), "bad_format");
  refuseUnless(key === null || (key instanceof Uint8Array && isPublicKey(key)), "bad_format");
  refuseUnless(isNameList(caps, 32) && (key !== null || caps.length === 0), "bad_format");
  refuseUnless(isUintUpTo(notBefore, MAX_TIME_S) && isUintUpTo(notAfter, MAX_TIME_S), "bad_format");
  refuseUnless(notBefore <= notAfter && notAfter <= gen + D_MAX, "bad_format");
  refuseUnless(record.expires === notAfter * 1000n, "bad_format");
  return { slot, gen, key, caps, notBefore, notAfter };
}

function requireIdentityEnvelope(record: SignedRecord): void {
  refuseUnless(!record.del && record.signer === null && record.must.length === 0, "bad_format");
}

function isPublicKey(key: Uint8Array): boolean {
  return key.length >= 2 && key.length <= 128 && (key[0] !== 1 || key.length === 33);
}

function isBytes(value: Cbor | undefined, length: number): value is Uint8Array {
  return value instanceof Uint8Array && value.length === length;
}

function isUintUpTo(value: Cbor | undefined, limit: bigint): value is bigint {
  return isUint(value) && value <= limit;
}

/** A list of distinct text strings of 1 to 64 bytes. */
function isNameList(value: Cbor | undefined, limit: number): value is string[] {
  if (!Array.isArray(value) || value.length > limit || new Set(value).size !== value.length) return false;
  return value.every((name) => typeof name === "string" && name !== "" && Buffer.byteLength(name) <= 64);
}

function isZero(bytes: Uint8Array): boolean {
  return bytes.every((byte) => byte === 0);
}
