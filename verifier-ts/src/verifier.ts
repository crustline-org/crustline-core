// Steps 6 and later of CRUST-1, section 7, the identity state of CRUST-2, section 5, and its use in CRUST-5.
import { verify } from "./ed25519.ts";
import { serverIdOf } from "./identity.ts";
import {
  D_MAX, type DelegationBody, type InceptionBody, Refusal, type ResultCode, type SignedRecord, parseRecord, refuseUnless, signingMessage,
} from "./record.ts";

export type Result = "ok" | ResultCode;

const DELTA = 300_000n;
const ED25519 = 1;

interface Slot {
  /** The first accepted delegation of the current generation. If the slot is disputed, only its `gen` has a meaning. */
  delegation: DelegationBody;
  /** The lowest record hashes of the current generation, in ascending order. Two of them mean a dispute. */
  hashes: string[];
}

interface IdentityState {
  rootPub: Uint8Array;
  slots: Map<string, Slot>;
}

/** Judges records of one network and remembers the identity records it accepts. */
export class Verifier {
  readonly #net: Uint8Array;
  readonly #identities = new Map<string, IdentityState>();
  #now = 0n;

  constructor(net: Uint8Array) {
    if (net.length !== 8) throw new RangeError("a network identifier has 8 bytes");
    this.#net = net;
  }

  /** `now` is in Unix milliseconds and must not decrease from one call to the next. */
  process(wire: Uint8Array, now: bigint): Result {
    if (now < this.#now) throw new RangeError("the clock went back");
    this.#now = now;
    try {
      this.#check(wire, now);
      return "ok";
    } catch (error) {
      if (error instanceof Refusal) return error.code;
      throw error;
    }
  }

  /**
   * CRUST-5, section 4, step 3: the Ed25519 key of a slot for a signature that is not a record.
   * Throws a `Refusal` if there is none with this capability.
   */
  workingKey(subject: Uint8Array, slotName: string, capability: string, now: bigint): Uint8Array {
    const slot = this.#identities.get(hex(subject))?.slots.get(slotName);
    refuseUnless(slot !== undefined, "bad_chain");
    refuseUnless(slot.hashes.length === 1, "disputed");
    const { key, caps, notBefore, notAfter } = slot.delegation;
    refuseUnless(notBefore * 1000n <= now + DELTA, "future_ts");
    refuseUnless(now <= notAfter * 1000n, "expired");
    refuseUnless(key !== null && caps.includes(capability), "bad_chain");
    refuseUnless(key[0] === ED25519, "unsupported_version");
    return key.slice(1);
  }

  #check(wire: Uint8Array, now: bigint): void {
    const parsed = parseRecord(wire);
    // Step 6
    refuseUnless(Buffer.compare(parsed.record.net, this.#net) === 0, "wrong_network");
    switch (parsed.kind) {
      case "inception":
        return this.#inception(parsed.record, parsed.inception);
      case "delegation":
        return this.#delegation(parsed.record, parsed.delegation, now);
      case "other":
        return this.#other(parsed.record, now);
    }
  }

  /** CRUST-2, section 3.2, steps 7 and 8. */
  #inception(record: SignedRecord, { rootPub }: InceptionBody): void {
    refuseUnless(rootPub[0] === ED25519, "unsupported_version");
    requireSignature(record, rootPub);
    const id = hex(serverIdOf(record.payload));
    if (!this.#identities.has(id)) this.#identities.set(id, { rootPub: rootPub.slice(), slots: new Map() });
  }

  /** CRUST-2, section 4.1, steps 7 to 10. */
  #delegation(record: SignedRecord, delegation: DelegationBody, now: bigint): void {
    const identity = this.#identities.get(hex(record.subject));
    refuseUnless(identity !== undefined, "bad_chain");
    requireSignature(record, identity.rootPub);
    refuseUnless(record.ts <= now + DELTA && delegation.gen * 1000n <= now + DELTA, "future_ts");
    refuseUnless(now <= (delegation.gen + D_MAX) * 1000n, "expired");

    const hash = hex(record.hash);
    const slot = identity.slots.get(delegation.slot);
    if (slot === undefined || delegation.gen > slot.delegation.gen) {
      const key = delegation.key?.slice() ?? null;
      identity.slots.set(delegation.slot, { delegation: { ...delegation, key }, hashes: [hash] });
      return;
    }
    refuseUnless(delegation.gen === slot.delegation.gen, "stale");
    if (!slot.hashes.includes(hash)) {
      // Authentic, so it enters the state although it is reported as a dispute.
      slot.hashes = [...slot.hashes, hash].sort().slice(0, 2);
      throw new Refusal("disputed");
    }
  }

  /** CRUST-1, section 7, steps 7 to 9. */
  #other(record: SignedRecord, now: bigint): void {
    const { signer, ts, expires } = record;
    const slot = signer && this.#identities.get(hex(record.subject))?.slots.get(signer.slot);
    refuseUnless(signer !== null && slot != null, "bad_chain");
    refuseUnless(slot.hashes.length === 1, "disputed");
    const { gen, key, caps, notBefore, notAfter } = slot.delegation;
    refuseUnless(signer.gen === gen && key !== null && caps.includes("announce"), "bad_chain");
    refuseUnless(notBefore * 1000n <= ts && ts <= notAfter * 1000n, "bad_chain");
    refuseUnless(key[0] === ED25519, "unsupported_version");

    requireSignature(record, key);

    refuseUnless(ts <= now + DELTA, "future_ts");
    refuseUnless(expires > now, "expired");
    refuseUnless(now <= notAfter * 1000n, "expired");
  }
}

/** `publicKey` includes the algorithm byte. */
function requireSignature(record: SignedRecord, publicKey: Uint8Array): void {
  refuseUnless(verify(record.signature, signingMessage(record.hash), publicKey.subarray(1)), "bad_signature");
}

function hex(bytes: Uint8Array): string {
  return Buffer.from(bytes).toString("hex");
}
