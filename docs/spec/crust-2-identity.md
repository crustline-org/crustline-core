# CRUST-2: Identity

| | |
|---|---|
| **Status** | Draft 1. Any part may change until the proof of concept is complete |
| **Covers** | Recovery phrase, key derivation, ServerID, delegations, identity state, conflicts |
| **Does not cover yet** | Replacement of the root key, the encrypted backup file, player identity |
| **Depends on** | [CRUST-1](crust-1-records.md), including its notation |
| **Test vectors** | [`vectors/`](vectors/README.md) |

A game server is identified by a key its owner holds, not by its address or by an account. The owner keeps a 24-word phrase offline. The phrase alone is enough to restore the identity on a new machine, without the old machine and without any Hub.

```mermaid
flowchart TD
    phrase["Recovery phrase<br/>24 words, kept offline"] -->|HKDF| root["Root key"]
    phrase -->|HKDF| next["Next root key<br/>only its hash is published"]
    root --> inception["Inception"]
    next -.->|hash| inception
    inception -->|SHA-256| id["ServerID"]
    root -->|signs| delegation["Delegation<br/>slot, generation, key, capabilities"]
    delegation --> working["Working key<br/>on the server"]
    working -->|signs| records["Announcements and other records"]
```

Hubs use the same model, and their identifier is called a HubID. This document says "ServerID" for both.

## 1. Recovery phrase

The secret is 32 bytes of entropy from a cryptographically secure random generator.

It is shown to the owner as 24 words, using the encoding of [BIP-39](https://github.com/bitcoin/bips/blob/master/bip-0039.mediawiki) for 256 bits of entropy and the English word list. The SHA-256 of that list, as the file `english.txt` in the BIP repository, is `2f5eed53a4727b4bf8880d8f3f199efc90e58503646d9ff8eff3a2ed3b24dbda`.

To decode a phrase:

1. Convert ASCII upper-case letters to lower case. Split at runs of whitespace, ignoring whitespace at either end. Whitespace means exactly these characters: U+0009 (tab), U+000A (line feed), U+000C (form feed), U+000D (carriage return) and U+0020 (space).
2. There MUST be exactly 24 words, all from the list.
3. Decode them to 32 bytes of entropy and an 8-bit checksum. The checksum MUST equal the first byte of `SHA-256(entropy)`.

> [!IMPORTANT]
> Only the *encoding* of BIP-39 is used. Its 64-byte seed, its PBKDF2 step and its optional passphrase are not. The input for key derivation is the 32 bytes of entropy.

## 2. Key derivation

Keys are derived with HKDF-SHA-256 ([RFC 5869](https://www.rfc-editor.org/rfc/rfc5869)):

```text
root_seed      = HKDF(IKM = entropy, salt = empty, info = "crustline/root"      || idx32, L = 32)
next_root_seed = HKDF(IKM = entropy, salt = empty, info = "crustline/root-next" || idx32, L = 32)
```

- `idx` is the identity number, from 0 to 2^32 − 1. The default is 0. Several identities can share one phrase.
- `idx32` is `idx` as 4 bytes, big-endian.
- The two labels are ASCII, with **no** zero byte at the end.
- Each output is an Ed25519 private key in the sense of RFC 8032, section 5.1.5: the 32-byte value that is hashed to obtain the scalar. Many libraries call it a seed.

`root_pub` and `next_root_pub` are the matching public keys in the form of CRUST-1, section 5: 33 bytes, starting with `0x01`.

## 3. Inception

The inception is the first record of an identity. It is a record of type `id.inception` in which every field is fixed or comes from the phrase, `idx` and the network identifier. There is nothing random in it and no time, so it can be reproduced exactly.

| Envelope field | Value |
|---|---|
| `v` | 1 |
| `net` | The network identifier |
| `type` | `id.inception` |
| `subject` | 32 zero bytes. The identifier cannot appear here, because it is computed from this payload |
| `tag` | Empty |
| `ts`, `expires` | 0 |
| `del` | `false` |
| `signer` | `[0]` |
| `must` | `[]` |
| `body` | As below |

```cddl
inception-body = {
  0 => bytes .size 33,       ; root_pub
  1 => uint .le 4294967295,  ; idx
  2 => bytes .size 32,       ; next_commit
}
```

`next_commit = SHA-256(next_root_pub)`, over all 33 bytes. It commits the owner to a future root key. Root key replacement is not part of this draft, but the commitment is present from the start so that identities created now can use it later.

An inception MUST contain exactly these fields. Unknown fields are not allowed in the envelope or in the body.

### 3.1 ServerID

```text
ServerID = SHA-256("crustline/v1/id\0" || payload)
```

The input is the payload of the inception, without its signature. Two valid signatures of one inception give the same ServerID.

The ServerID is a different value from the record hash of the inception, which has no label. Every other record of the identity carries the ServerID in `subject`. Wherever another rule needs the subject of an inception, such as in its replacement key, it is the ServerID and not the zero bytes.

### 3.2 Verifying an inception

Steps 1 to 6 are those of CRUST-1, section 7. For step 5(c), the fields have the values required above, where `root_pub` is any 33-byte string. Then:

| Step | Check | Result code |
|---|---|---|
| 7 | The first byte of `root_pub` is `0x01` | `unsupported_version` |
| 8 | The signature is valid under CRUST-1, section 4, with `root_pub` | `bad_signature` |

An inception does not expire, and no clock check applies.

## 4. Delegations

The root key signs nothing but identity records. For daily work it authorises other keys, each in a named **slot**. The game server's own key is in the slot `node`. Other slots can hold the keys of administrators or of a second machine.

A delegation is a record of type `id.delegation`:

| Envelope field | Value |
|---|---|
| `subject` | The ServerID |
| `tag` | The slot name as ASCII bytes. It follows the rules for `signer.slot` in CRUST-1 |
| `ts` | The signing time. It does not affect which delegation is current |
| `expires` | Exactly `not_after × 1000` |
| `del` | `false`. A slot is revoked as described below, not deleted |
| `signer` | `[0]` |
| `must` | `[]` |

```cddl
delegation-body = {
  0 => uint,                 ; gen: generation, Unix seconds
  1 => public-key / null,    ; key, or null to revoke the slot
  2 => [* tstr],             ; caps: capabilities
  3 => uint,                 ; not_before, Unix seconds
  4 => uint,                 ; not_after, Unix seconds
  * uint => any              ; unknown fields, keys 5 and above
}
```

- `gen` is the time of issue by the owner's clock. Each new delegation for a slot MUST have a greater `gen` than the one before. Because it is a time and not a counter, an owner who has only the phrase can issue a valid delegation without knowing the previous one.
- `gen`, `not_before` and `not_after` are at most 9 007 199 254 740.
- `not_before ≤ not_after`, and `not_after ≤ gen + D_MAX`, where `D_MAX` is 34 560 000 seconds (400 days).
- `key` is 2 to 128 bytes long. If its first byte is `0x01`, it is exactly 33 bytes long. A key of an unknown algorithm does not invalidate the delegation, but this verifier cannot accept records signed by that key. Whether the bytes are a usable Ed25519 key is not checked here either: signatures made with an unusable key fail under CRUST-1, section 4.
- `caps` has at most 32 entries of 1 to 64 bytes each, no two alike. Unknown capabilities are ignored.
- **Revocation:** `key` is `null` and `caps` is empty. If `key` is `null`, `caps` MUST be empty.

| Capability | Permits |
|---|---|
| `announce` | Signing all records other than `id.*` |
| `endpoint` | Proving the identity of the server's network endpoint |
| `token` | Issuing sign-in tokens |
| `admin.` followed by a name | Administrative actions, to be defined |

### 4.1 Verifying a delegation

Steps 1 to 6 are those of CRUST-1, section 7. Step 5(c) covers all the rules above. Then:

| Step | Check | Result code |
|---|---|---|
| 7 | The inception of `subject` is known | `bad_chain` |
| 8 | The signature is valid under CRUST-1, section 4, with the root key from the inception | `bad_signature` |
| 9 | (a) `ts ≤ now + DELTA` and `gen × 1000 ≤ now + DELTA` | `future_ts` |
| | (b) `now ≤ (gen + D_MAX) × 1000` | `expired` |
| 10 | (a) `gen` is not less than the current generation of the slot | `stale` |
| | (b) If `gen` equals the current generation, its record hash is one of those kept for the slot (section 5) | `disputed` |

A delegation past its `not_after` is still accepted until the limit in step 9(b). Its key can no longer sign, but it prevents an older delegation from returning.

A delegation that fails only at step 10(b) is authentic. The verifier MUST take it into the identity state, as section 5 describes, and report `disputed`.

## 5. Identity state

The state of an identity depends only on the *set* of accepted identity records, never on the order in which they arrived. For each slot:

1. The **current generation** is the greatest `gen` among its delegations.
2. If all delegations of that generation have one record hash, that delegation is **current**. A record signed under any other generation is not valid.
3. If there are two or more different record hashes in that generation, the slot is **disputed**. No key of the slot is valid.

A dispute means that the owner signed a contradiction or that the root key was stolen. A verifier MUST NOT choose a side, for example the delegation it saw first. A delegation with a greater `gen` ends the dispute.

As evidence of a dispute, a verifier MUST keep the two delegations of that generation with the lowest record hashes, compared bytewise, and MUST discard the others. All verifiers that received the same delegations therefore keep the same pair. A discarded delegation that arrives again is reported as `disputed` again and changes nothing.

When a delegation of a greater generation is accepted, records signed under the previous one stop being valid, even if the key is the same.

**Retention.** A verifier MUST keep the current delegation of each slot, including a revoked, expired or disputed one, while `now ≤ (gen + D_MAX) × 1000 + DELTA`. By then every earlier delegation has expired as well. If the current delegation were dropped sooner, a replaced one could be accepted again. The inception is kept for as long as any delegation is. An inception without a delegation MUST be kept for at least one hour after it was received, so that the delegation can follow separately.

After these periods a verifier MAY forget the slot or the whole identity. One that has forgotten an identity answers `bad_chain` where another still answers `expired`. This difference is permitted: both refuse the record.

**Number of slots.** An owner MUST NOT use more than 16 slots for one identity. A verifier MAY refuse a delegation that would create a 17th with the code `policy`. This is a local limit and not part of validity.

## 6. Recovery

To restore an identity on a new machine, the owner needs the phrase, `idx` if it is not 0, and the network identifier.

1. Decode the phrase and derive both root keys (sections 1 and 2).
2. Build the inception and compute the ServerID (section 3). Show it, so that the owner can compare it with a saved value.
3. Create a new working key.
4. Sign a delegation for the slot `node` with `gen` equal to the current time.

No Hub is needed. Whoever receives the new delegation stops accepting the old key.

If the clock of the new machine is behind the time of the last delegation, the new delegation is refused as `stale` by everyone who has the last one. Software SHOULD ask the owner to confirm the date and time.

The root keys, the entropy and the phrase MUST NOT be stored on the server by default, and SHOULD be erased from memory after signing.

## 7. Known limits

- **A stolen phrase means a lost identity.** The thief can issue ever newer delegations, and nobody can tell them from the owner's. The owner has to create a new identity.
- **A lost phrase cannot be replaced.** The server works until its delegation expires, at most 400 days after it was issued.
- **A verifier that has not seen a newer delegation** still accepts the old key until the old delegation expires.

## 8. Open points

| Point | Choice in this draft |
|---|---|
| Algorithm of the root key | First byte of `root_pub`. The architecture plan has a separate `alg` field |
| Slot name of a delegation | Only in `tag`, not repeated in `body`, so the two cannot disagree |
| What counts as a dispute | Any two different payloads of one generation, even if the key is the same |
| `id.rotate` | Reserved and rejected with `unsupported_version` until root key replacement has been reviewed independently |
| `D_MAX` and the limit of 16 slots | Estimates |
