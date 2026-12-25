# 3. Records and node identity

## 3.1 Cryptographic primitives

Only standard primitives are used, each for its standard purpose.

| Purpose | Primitive | Standard |
|---|---|---|
| Record signatures | Ed25519 with a strict verification rule (below) | RFC 8032 and the rule in this section |
| Hash | SHA-256 | FIPS 180-4 |
| Key derivation | HKDF-SHA-256 | RFC 5869 |
| Protecting a secret with a password | Argon2id with `p = 1`. Memory and number of passes are stored in the file and chosen by measurement. **[ASSUMPTION]**: initial values of 64 MiB and 3 passes | RFC 9106 |
| Encryption of secrets at rest | One cipher: XChaCha20-Poly1305. The "or AES-256-GCM" option was removed in revision 2.2: a single format is easier to verify | RFC 8439 does not describe a 192-bit nonce. The specification will give a separate exact reference to the definition of XChaCha20 or, if one cannot be pinned down, will use ChaCha20-Poly1305 per RFC 8439 with a new key for each file. To be decided before the file format is fixed |
| Phrase encoding | The BIP-39 word list, only as an encoding of entropy. The input to HKDF is the original 32 bytes of entropy, not the 64-byte BIP-39 seed | BIP-39 |
| Encoding of signed data | Deterministic CBOR in Crustline's narrow profile (below) | RFC 8949, section 4.2.1 |
| Signatures on update metadata | Ed25519 and ECDSA P-256. Only in TUF metadata ([9.2](09-updates.md#92-trust-model-tuf)). P-256 is not used in network records | RFC 8032, FIPS 186-5 |
| Transport | TLS 1.3 | RFC 8446 |

Every key in the protocol carries an algorithm byte. This makes it possible to add another signature scheme through an ordinary key replacement.

**Strict Ed25519 verification rule.** **[DECISION of revision 2.2, approved]** A reference to RFC 8032 is not enough. According to the measurements in `tech/03-storage-crypto.md`, 4.2, common libraries give five different sets of answers on edge cases. A key owner could create a record that some Hubs accept and others reject, and catalogs would diverge forever, contrary to [4.9](04-synchronization.md#49-convergence-and-acceptable-divergence). Condition V2 ([4.2](04-synchronization.md#42-three-classes-of-rules)) is therefore defined as follows:

1. `S < L`.
2. The public key is canonically encoded and is not of small order.
3. `R` is not of small order.
4. The equation without the cofactor is checked: `R` is computed and compared byte by byte.
5. Batch verification is not used.

In the reference implementation this is `verify_strict` from `ed25519-dalek`; in the second verifier it is libsodium. The rule is part of CRUST-1, together with test vectors for all points of small order. Agreement between the two implementations is checked in the PoC (K-2).

**Narrow CBOR profile.** **[DECISION of revision 2.2, approved]** RFC 8949 describes two key orders, and there is no ready-made approved profile. According to the measurements in `tech/03-storage-crypto.md`, 3.2, libraries accept non-canonical input by default, including duplicate keys. The Crustline profile:

1. RFC 8949, 4.2.1: shortest encoding of numbers, definite lengths, bytewise key order, duplicate keys forbidden.
2. No floating-point numbers, tags or the value `undefined`.
3. Keys of one map are all of one kind: either unsigned integers or text.
4. Size limits are checked before parsing; limits on depth and number of items are checked during parsing, before memory is allocated for the content.
5. Check on input: parse, encode again, compare the bytes. On a mismatch, reject with `bad_format`.
6. Keys are numeric in the envelope and in frequent record types. The registry of numbers is kept in CRUST-1, and numbers are never reused.

Record schemas are described in CDDL (RFC 8610) and checked with test vectors.

**Project rule.** No cryptographic constructions of our own are introduced. Anything beyond the direct use of the primitives listed above first goes through an analysis of existing standards and proven implementations in P0, and then through an independent cryptographic audit. Until the audit, the simplified profile applies.

## 3.2 Record envelope

```text
Record {
  v        : 1                  major version of the envelope
  net      : bytes(8)           network identifier
  type     : text               record type
  subject  : bytes(32)          subject identifier (ServerID, HubID or publisher's key)
  tag      : bytes(0..64)       tag for several records of one type from one subject
  ts       : u64                author's signing time, Unix milliseconds. Determines the order of versions
  expires  : u64                moment of expiry, Unix milliseconds
  del      : bool               deletion record (tombstone)
  signer   : KeyRef             signing key: slot and delegation generation
  must     : [text]             capabilities without which the record cannot be interpreted
  body     : map                content, depends on the type
  sig      : bytes(64)
}
```

**Wire form.** **[DECISION of revision 2.2, approved]**

```text
wire    = [ payload : bytes, sig : bytes(64) ]
payload = deterministic CBOR of all Record fields except sig
sig     = Ed25519("crustline/v1/record\0" || SHA-256(payload))
h(r)    = SHA-256(payload)
```

- The signature is verified over the received `payload` bytes: there is no need to cut out a field and reassemble the record. An incoming record is processed in this order:
  1. Limits on size, depth and number of items.
  2. Strict parsing of the envelope and the common fields of `payload` under the profile in [3.1](#31-cryptographic-primitives). This is necessary before the signature is verified, because the signing key and the subject are named inside `payload`.
  3. Lookup of the signer's key and its chain.
  4. Verification of the signature under the strict rule.
  5. Only then, interpretation of the `body` field according to the record type.

  `tech/03-storage-crypto.md`, 3.3, says "the signature is verified before parsing". In that form it cannot be done, and the plan uses the order above: before the signature is verified, only the envelope with the common fields is parsed, without interpreting the content.
- A Hub stores and serves the original bytes and never re-encodes a record. A record with an unknown field or of an unknown type therefore passes through a Hub of an earlier version unchanged (check K-3).
- The record hash `h(r)` is taken over `payload`, not over the record with its signature. Otherwise a key owner, by issuing different valid signatures of the same content, would create false `equivocated` conflicts ([4.4](04-synchronization.md#44-duplicates-and-sequence-conflicts)).

**Change from revision 2.1.** Previously the signature was computed over the "bytes of the record without sig", and `h(r)` over the bytes of the whole record. Basis for the change: `tech/03-storage-crypto.md`, 3.3.

The label for a record signature is `"crustline/v1/record\0"`. Every other signing purpose (player sign-in, endpoint proof, token) uses its own label, so that a signature made for one purpose does not fit another.

**Replacement key** of a record: `K = (type, subject, tag)`. For the types `server.profile` and `server.announce` the `tag` field contains the game identifier ([4.8](04-synchronization.md#48-synchronization-mechanisms), [11.2](11-protocols-and-data.md#112-record-types)), and the record body does not repeat it. The reason: a Hub of an earlier version stores a record without interpreting its body, so checking the body against `tag` would give an old and a new Hub different validity, while convergence depends on validity being the same. The game is therefore part of the key, and a record's scope is known from its header, including for a deletion record with an empty body.

**Change from revision 1.** Previously the order of versions was set by an author's counter with no upper bound. The holder of a stolen key could publish a record with the maximum counter value and block updates forever. Now the order is set by the author's signing time, and every verifier rejects records from the future ([4.2](04-synchronization.md#42-three-classes-of-rules), rule V4). The order is still determined only by the author: the verifier does not order records by its own clock, it only bounds the value from above.

## 3.3 Node key model

The model is the same for a game server and for a Hub.

```text
 cold secret (24-word phrase, held by the owner, outside the node)
        |
        | HKDF, label "crustline/root" and identity number idx
        v
 K_root  ----- signs ----->  inception        ServerID = SHA-256(label || inception payload)
        |
        | signs delegations
        v
 delegation { slot, gen, key, caps, not_before, not_after }
        |
        +--> slot "node"    : the node's working key, rights: announce, endpoint, token
        +--> slot "admin-1" : an administrator's key, rights: admin.* (a list)
        +--> slot "node-2"  : a second node of the same server (optional)
```

| Object | Where it is | What it can do |
|---|---|---|
| Cold secret | With the owner: paper, password manager. Not stored on the node | Everything the root can do |
| `K_root` | Derived from the cold secret for the duration of an operation, then erased | Sign delegations and their revocation |
| Working key, slot `node` | On the node, in a file readable only by the service user | Sign announcements, respond in the handshake, issue sign-in tokens |
| Keys of other slots | With administrators or on a second node | Only the rights listed in the delegation |

A **delegation** is a record of type `id.delegation` with `tag = slot`. Fields:

- `gen`: generation. Equal to the time the delegation was issued, in Unix seconds by the root owner's clock. Each later delegation of a slot has a strictly greater `gen`. A verifier rejects a delegation with `gen > now + Δ`. **Change in revision 2.1:** previously the generation increased by one, and recovery required knowing the previous value. Now the holder of the phrase issues a valid delegation without knowing the earlier state ([3.4a](#34a-serverid-recovery-what-exactly-is-needed)).
- `key`: the public key, or empty. An empty key means the slot is revoked.
- `caps`: list of rights. A record signed by a key without the required right is invalid.
- `not_before`, `not_after`: validity period. `not_after ≤ gen + D_max` is mandatory, where `D_max` is 400 days. **[ASSUMPTION]** about the value. It follows that any delegation with a generation lower than `G` expires before the moment `G + D_max`. The retention period for evidence in [4.5](04-synchronization.md#45-identity-records) is based on this.

**Identity state** `I(subject)` is a deterministic function of the set of known identity records: the inception and all delegations. For each slot, the delegation with the highest `gen` is current. A record signed by the key of slot `s`, generation `g`, is valid only if `g` is the current generation of slot `s`, the record's `ts` lies within the delegation's validity period, and that period has not expired by the verifier's clock ([4.2](04-synchronization.md#42-three-classes-of-rules), conditions V3 and V9).

## 3.4 Profile A: cold root (MVP)

**[DECISION]** In the MVP the root key does not change. It is derived from the phrase and is needed only to issue delegations.

**Creating an identity.**

1. The setup wizard generates 256 bits of entropy and shows the owner a 24-word phrase.
2. `K_root` and the next root key are derived from the phrase and the identity number `idx` (0 by default). The inception is signed: `{ alg, root_pub, net, idx, next_commit }`.
3. `ServerID = SHA-256("crustline/v1/id\0" || inception payload)`, that is, over the content of the inception **without its signature**.
4. A working key is created. `K_root` signs a delegation for slot `node` with a generation equal to the current time.
5. `K_root` and the phrase are erased from memory and are not written to disk. The phrase and the password are handled by a separate short-lived process that exits immediately after signing. Reasons: erasing memory is harder to guarantee in a long-lived process, and while it runs, Argon2id takes up memory comparable to the node's entire limit from [12.4](12-usability.md#124-minimum-resource-requirements).

The `next_commit` field is always filled in ([3.5](#35-profile-b-root-rotation-with-prior-commitment-after-the-audit)), so that an identity created in the MVP can later be moved to profile B without changing its ServerID.

The owner may choose to store `K_root` on the node, encrypted with a password, in order to renew the delegation without entering the phrase. This is an optional convenience with an obvious cost: a break-in to the node plus guessing the password yields the root.

## 3.4a ServerID recovery: what exactly is needed

**Correction of a contradiction in revision 2.** Previously the inception contained a random value `salt` and a time `created`. They cannot be obtained from the phrase, so the claimed recovery "from the phrase alone" was impossible without a copy of the inception from the old machine or from a Hub. In addition, a new delegation required knowing the previous generation.

**[DECISION]** The inception is fully deterministic.

| Inception field | Where it comes from during recovery |
|---|---|
| `alg` | A constant of the protocol version |
| `root_pub` | `HKDF(phrase entropy, "crustline/root" ‖ idx)`. The phrase entropy is the original 32 bytes, not the BIP-39 seed |
| `net` | Network identifier. Set by the distribution; for a private network, entered by the owner |
| `idx` | Identity number. 0 by default. Allows several servers on one phrase |
| `next_commit` | `SHA-256` of the key `HKDF(phrase entropy, "crustline/root-next" ‖ idx)` |
| Signature | Not part of the ServerID. **Change in revision 2.2:** not every Ed25519 implementation is deterministic (`tech/03-storage-crypto.md`, 3.3), so the ServerID is computed over the content without the signature. Two valid signatures of one inception give one ServerID |

The inception contains no random fields and no time. A server no longer states the creation time of its own identity. The age of an identity for reputation purposes is determined only from signed observations by third parties (section [10](10-reputation.md)), as before.

**What is necessary and sufficient.**

| What the owner has | What can be recovered without the old machine and without a single Hub | What is lost |
|---|---|---|
| The phrase, `idx` and the network identifier | The ServerID, the root, a new delegation, a new working key. The server accepts direct connections, and clients that saved the server verify the same ServerID | The node configuration and the database of accounts and bans; delegations of the other slots are issued again |
| The same plus the identity backup package | In addition: the list of slots and their rights, the list of Hubs, the configuration | The database of accounts and bans, if there is no copy of it |
| The same, the package and a data backup | Everything | Nothing, except records made after the backup |
| Only the package, without the phrase | Nothing that requires the root. The package does not contain the root key | The identity, once the delegations expire (row L10) |

If the owner has chosen a second phrase for the next key in profile B ([3.5](#35-profile-b-root-rotation-with-prior-commitment-after-the-audit)), recovery needs both phrases, or the first phrase and a package that holds the `next_commit` value.

**Identity backup package.** An optional file that the setup wizard offers to save and the node updates on every change. It contains only non-secret and operational data: the inception, the current delegations of all slots, `idx`, the network identifier, the list of Hubs, the configuration, and the highest `ts` of the node's own records. The package does not contain the root key or the phrase. It is encrypted with a key derived from the owner's password through Argon2id, so that it can be stored in the cloud.

The package is a convenience, not a requirement: the first row of the table works without it. A separate backup of the data (the database of accounts, bans and settings) is made with a node command and kept by the owner.

**Recovery procedure without the network.** The owner installs the node, chooses "restore" and enters the phrase and, if necessary, `idx`. The node reproduces the inception, shows the ServerID for comparison with the saved value, issues a delegation with `gen` equal to the current time, and starts working. Because the `gen` of the new delegation is greater than any earlier one, the earlier keys are invalid for everyone who receives it. No contact with a Hub is required. Verified by test R5-12.

**Limitation.** If the new machine's clock is behind the time of the last earlier delegation, the new delegation will not be accepted by those who know the later one. During recovery the node asks the owner to confirm the date and time. If Hubs are available, the value is additionally checked by the startup check in [3.7](#37-protection-against-rollback-after-restoring-from-a-backup).

**Renewal.** The node warns in advance that a delegation is about to expire: 60, 30 and 7 days before. The owner enters the phrase, and a delegation of the next generation is issued with the same key or a new one. The ServerID does not change.

## 3.5 Profile B: root rotation with prior commitment (after the audit)

Profile A does not protect against compromise of the root itself. Profile B adds this.

**Basis.** It uses prior commitment to the next key (pre-rotation) in the form defined in the KERI specification (Key Event Receipt Infrastructure, Trust over IP Foundation, version 1.1 of January 2026). **[ASSUMPTION]**: the version and status are taken from the header of the document found and must be verified in P0. There is no new cryptography here: it is a hash commitment and an Ed25519 signature. Only the protocol rules are new, which is why they require an audit.

**Rules.**

- The inception contains `next_commit = SHA-256(next_root_pub)`.
- A rotation event: `id.rotate { n, prev, new_root_pub, next_commit }`, where `prev` is the hash of the content (`payload`) of the previous establishment event (inception or rotation), and `SHA-256(new_root_pub)` equals the `next_commit` of the previous event.
- **A rotation event is signed only by the new key** `new_root_pub`. A signature by the previous root is neither required nor taken into account.
- After rotation `n`, all delegations issued by a root with a number lower than `n` are invalid. The new root issues new ones.

**Correction of a contradiction in revision 1.** Previously rotation required signatures by both the old and the new key. Losing the current key therefore made rotation impossible, although that is exactly the case it is needed for. Now the authority to rotate belongs only to the next key, committed to in advance. This matches the KERI model.

**Where the next key is kept.** Separately from the current root. By default it is derived from the same phrase with a different label. This protects against a leak of the file containing the root, but not against a leak of the phrase. An owner who also needs protection against a leak of the phrase uses a second phrase.

**What remains open until the audit (task R-1 in [18.4](18-open-questions.md#184-research-tasks)):**

- Whether to adopt the KERI event log format in full or a reduced profile.
- Whether witnesses are needed. This plan has none.
- How verifiers of the MVP version behave, given that they do not process rotation events.

Profile B is not implemented until the audit gives a positive conclusion, and the `id.rotate` format is considered reserved.

## 3.6 Formal description of the life cycle

The "ServerID" column shows whether the identifier is preserved. This is a verifiable requirement: tests R5-1…R5-12 compare the ServerID before and after each operation.

| No. | Event | What the owner has | Action | Result | ServerID |
|---|---|---|---|---|---|
| L1 | Creation | Nothing | [3.4](#34-profile-a-cold-root-mvp), steps 1–5 | A new identity | Created |
| L2 | Delegation of a working key | Phrase | `K_root` signs an `id.delegation` for the slot | The slot's key is in effect | Preserved |
| L3 | Planned replacement of a working key | Phrase | A delegation with a new `gen` and a new key | The old key is invalid for everyone who has seen the new delegation | Preserved |
| L4 | Loss of the working key (disk, machine) | Phrase | Same as L3 | The server lives on, on a new machine | Preserved |
| L5 | Compromise of the working key | Phrase | Same as L3. Records signed with the old key become invalid and are deleted by Hubs ([4.5](04-synchronization.md#45-identity-records)) | The thief loses the ability to sign. For those who have not seen the new delegation, the window is limited by the delegation's validity period | Preserved |
| L6 | Revocation of a slot | Phrase | A delegation with a new `gen` and an empty key | The slot is revoked | Preserved |
| L7 | Recovery from the cold secret after losing the whole node | Phrase, `idx`, network identifier | [3.4a](#34a-serverid-recovery-what-exactly-is-needed). The inception is reproduced from the phrase; a delegation with `gen` equal to the current time. Neither a Hub nor the old machine is needed | The server is restored | Preserved |
| L8 | Restoring a node from an old backup | A copy with the previous working key | At startup the node asks Hubs for its state ([3.7](#37-protection-against-rollback-after-restoring-from-a-backup)). If its generation is current, it continues with a `ts` above the known one. If the generation has been replaced, it stops publishing and asks for a new delegation | No rollback of records and no publishing with a revoked key | Preserved |
| L9 | Several devices | Phrase | A separate slot for each device, with its own rights | The devices are independent. Revoking one does not affect the others | Preserved |
| L10 | Loss of the cold secret while the working key exists | Working key | Nothing can be done | The server works until the delegation expires; after that the identity cannot be renewed | Lost on expiry |
| L11 | Compromise of the cold secret, profile A | — | There is no automatic protection | The identity is considered lost. The owner creates a new one and announces this outside the protocol | Lost |
| L12 | Compromise of the root, profile B | Next key | `id.rotate` signed by the next key | The thief can neither issue a valid delegation after the rotation nor perform a rotation | Preserved |
| L13 | Loss of the current root, profile B | Next key | Same as L12 | The identity continues | Preserved |
| L14 | Conflicting delegations: same `gen`, different keys | — | [3.8](#38-identity-conflicts) | "Disputed" state | Preserved, but flagged |
| L15 | Conflicting rotations: same `n`, different content, profile B | — | [3.8](#38-identity-conflicts) | "Disputed" state | Preserved, but flagged |

**Acceptable recovery** is defined as an operation from rows L2–L9, L12 or L13. After any of them, any verifier that has received the new identity records computes the same ServerID and accepts the server's new records.

## 3.7 Protection against rollback after restoring from a backup

When it starts, a node performs a **startup check** before its first publication:

1. It asks its Hubs for the state of its own identity and the highest `ts` of its records.
2. If the current generation of its slot is higher than the local one, publishing is forbidden. The node tells the owner that the phrase must be entered. The same happens if a Hub reports that the slot has been revoked.
3. Otherwise the next record gets `ts = max(local time, highest known ts + 1)`.
4. If no Hub is available, the node publishes with `ts = max(local time, locally stored ts + 1)` and repeats the check at the first opportunity.
5. The node stores the highest time it has seen and does not sign records while the clock is behind it by more than `Δ`, until the owner confirms the time ([4.7a](04-synchronization.md#47a-protection-against-rollback-of-the-system-clock)).

## 3.8 Identity conflicts

An identity conflict exists when there are two identity records with valid signatures that cannot both be true:

- two delegations of one slot with the same `gen` and different content, that is, a different hash `h`. A different validity period with the same key is also a conflict;
- two rotation events with the same `n` and different content.

Both records are signed by the same key. Either the key has been compromised, or the owner has signed something contradictory.

**[DECISION]** Rules that do not depend on the order of arrival:

1. Every node that has received both records keeps both as evidence and moves the identity to the `disputed` state. The state is a function of the set of records, so it is the same for everyone who has seen both.
2. While a slot is in the `disputed` state, none of the disputed keys is considered current.
3. A dispute over a delegation is resolved by a delegation with a higher `gen`, signed by the root. Only the owner of the root can do this. Both disputed records are then deleted under the general rule in [4.5](04-synchronization.md#45-identity-records).
4. A dispute over a rotation in profile B is never resolved automatically. Nodes do not choose a branch themselves.
5. A client with a saved server in the `disputed` state does not connect automatically and shows a warning. The user decides.
6. A Hub continues to serve the identity records with the dispute and both pieces of evidence, so that everyone can see for themselves.

**Change from revision 1.** Previously the branch seen first was preferred. That is a subjective order: two honest Hubs could reach different conclusions, and an attacker could influence the outcome by delivering their branch earlier. Now the outcome is the same for everyone and conservative.

**Residual risk.** In profile A, the holder of a stolen root can issue delegations of ever higher generations. This is indistinguishable from an ordinary key replacement and is not a dispute. Profile A has no protection against it (row L11).

## 3.9 Binding the transport to the identity

The node endpoint uses HTTPS: TLS 1.3 over TCP with HTTP/2 as the mandatory path and HTTP/3 as the second ([17.1](17-rationale.md#171-chosen-technologies)), with a self-signed certificate. The scheme below needs only the peer's certificate, so it is the same for both paths. In the application-level handshake the node signs the following with its working key: a label, the client's nonce, its own ServerID, a hash of the certificate's public key, and a validity period. The client compares the hash with the connection's certificate. No certificate authority is needed. A change of address breaks nothing, because the client verifies the key, not the address.

---

Previous: [2. Architecture](02-architecture.md) · [Plan index](README.md) · Next: [4. Hub synchronization: a formal model](04-synchronization.md)
