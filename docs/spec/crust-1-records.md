# CRUST-1: Records

| | |
|---|---|
| **Status** | Draft 1. Any part may change until the proof of concept is complete |
| **Covers** | Encoding, envelope, hashing, signatures, common fields, limits, verification order |
| **Does not cover yet** | The contents of `body` for each record type, except identity records ([CRUST-2](crust-2-identity.md)) |
| **Test vectors** | [`vectors/`](vectors/README.md) |

The words MUST, MUST NOT, SHOULD and MAY are used as described in [BCP 14](https://www.rfc-editor.org/info/bcp14) (RFC 2119 and RFC 8174).

A **record** is a signed statement about one subject, such as a game server. Anyone can store and forward a record, and anyone can verify it without trusting whoever delivered it. For that to work, every implementation must reach the same verdict on the same bytes. This document is strict wherever common libraries are known to disagree.

## 1. Notation

| Notation | Meaning |
|---|---|
| `a \|\| b` | Concatenation of byte strings |
| `"text\0"` | The ASCII bytes of the text followed by one zero byte |
| `SHA-256(x)` | FIPS 180-4, 32-byte output |
| `now` | The verifier's current time in Unix milliseconds. It MUST NOT decrease while the verifier runs |
| `DELTA` | Permitted clock difference: 300 000 ms |

Structures are described in CDDL ([RFC 8610](https://www.rfc-editor.org/rfc/rfc8610)). Where CDDL and prose differ, the prose is authoritative.

## 2. CBOR profile

Records are encoded in CBOR ([RFC 8949](https://www.rfc-editor.org/rfc/rfc8949)), restricted as follows. An encoding is **valid** only if it satisfies every rule.

1. **Core deterministic encoding** (RFC 8949, section 4.2.1). Integers, lengths and counts use the shortest form. Indefinite lengths are forbidden.
2. **Map keys** are sorted in ascending bytewise order of their *encoded* form. Duplicate keys are forbidden.
3. **Keys of one map have one kind:** either all unsigned integers or all text strings. Different maps in one record may use different kinds.
4. **Permitted items** are unsigned integers, negative integers, byte strings, text strings, arrays, maps, `false`, `true` and `null`. Floating-point numbers, tags, `undefined` and all other simple values are forbidden.
5. **Integers** cover the full CBOR range, from −2^64 to 2^64 − 1. An implementation MUST NOT lose precision, including in fields it does not recognise.
6. **Text strings** are valid UTF-8. No Unicode normalisation is applied or checked.
7. **Nothing follows** the single top-level item.
8. **Depth** is at most 8. A top-level item has depth 1, and an item inside an array or map has the depth of that array or map plus 1.
9. **Item count** is at most 1024. Every data item counts as one: each scalar, array, map, map key and map value. Arrays and maps count in addition to their contents.

Rules 8 and 9 MUST be enforced during decoding, before memory is reserved for the contents of an array or map. A declared length MUST be checked against the bytes that remain.

An implementation MAY enforce rules 1 and 2 by decoding, encoding the result again and comparing the bytes. This catches a duplicate key only if the decoder keeps or reports duplicates.

> [!WARNING]
> Many CBOR libraries accept overlong integers, wrong key order and duplicate keys by default. Two programs that resolve a duplicate key differently would read one correctly signed record in two ways.

For text keys, rule 2 places shorter keys first, because the encoded form starts with the length. The older ordering of RFC 8949, section 4.2.3, gives the same result here because of rule 3.

## 3. Envelope

### 3.1 Wire form

```cddl
wire = [
  payload : bytes,           ; an encoded `record`
  sig     : bytes .size 64,
]
```

`wire` is itself encoded in the profile of section 2. For the depth and item limits, `wire` and the contents of `payload` are separate top-level items: the byte string `payload` is one item of `wire`, and counting starts again inside it.

The payload travels as the exact bytes that were signed. A program that stores or forwards a record MUST keep and send those original bytes. It MUST NOT encode the record again. This lets a record with unknown fields, or of an unknown type, pass unchanged through older software.

### 3.2 Record

```cddl
record = {
  0  => 1,                         ; v: envelope version
  1  => bytes .size 8,             ; net: network identifier
  2  => tstr,                      ; type: record type
  3  => bytes .size 32,            ; subject
  4  => bytes .size (0..64),       ; tag
  5  => uint,                      ; ts: signing time, Unix milliseconds
  6  => uint,                      ; expires: Unix milliseconds
  7  => bool,                      ; del: true for a deletion record
  8  => signer,                    ; which key signed
  9  => [* tstr],                  ; must: capabilities needed to interpret the record
  10 => { * uint => any } / { * tstr => any },   ; body
  * uint => any                    ; unknown fields, keys 11 and above
}

signer = [0]                       ; the root key of the subject
       / [1, slot: tstr, gen: uint]   ; a delegated key of the subject
```

All fields 0 to 10 are REQUIRED, including those with an empty value.

| Field | Rules |
|---|---|
| `type` | 1 to 64 bytes. Matches `[a-z][a-z0-9-]*(\.[a-z0-9-]+)*` |
| `tag` | Distinguishes several records of one type for one subject. Empty if there is only one |
| `ts`, `expires` | At most 2^53 − 1 |
| `signer.slot` | A slot name: 1 to 32 bytes, matching `[a-z0-9-]+` |
| `signer.gen` | At most 9 007 199 254 740 |
| `must` | At most 16 entries of 1 to 64 bytes each, no two alike. The order has no meaning, but it is signed |

The upper bounds on times let an implementation convert seconds to milliseconds and still represent the result exactly in a double-precision number.

**Unknown fields.** A field with a key of 11 or above MUST NOT cause a record to be rejected, provided the encoding is valid. A new field that can safely be ignored gets a new number. Field numbers are never reused. (An `id.inception` record is an exception: it has no unknown fields, see CRUST-2.)

**Unknown capabilities.** An unknown entry in `must` does not make a record invalid. A verifier stores and forwards such a record, but MUST NOT interpret its body or show its contents as understood. CRUST-2 requires an empty `must` list in identity records, because every verifier has to understand them. That is a rule of those types and is checked in step 5(c) of section 7, not in step 4.

### 3.3 Hash and signature

```text
hash = SHA-256(payload)
sig  = Ed25519-Sign(private key, "crustline/v1/record\0" || hash)
```

The signed message is always 52 bytes: a 20-byte label and a 32-byte hash.

The record hash covers the payload and not the signature. The holder of a key can produce several valid signatures of the same payload, and these must count as one record.

Signatures made for another purpose MUST use another label, so that a signature cannot be moved from one purpose to another.

### 3.4 Replacement key

Two records are versions of the same thing if they have the same **replacement key** `K = (type, subject, tag)`. The rules that decide which version wins belong to CRUST-3.

## 4. Ed25519 verification

RFC 8032 leaves edge cases open, and widely used libraries decide them differently. The owner of a key could exploit this to create a record that some Hubs accept and others reject. A signature `R || S` by public key `A` over message `M` is therefore valid only if **all** of these conditions hold:

1. `S`, read as a little-endian integer, is less than the group order `L`.
2. `A` is a canonical encoding of a curve point: its y-coordinate is less than 2^255 − 19, and the encoding with x = 0 has a sign bit of 0.
3. `A` does not have small order, that is, `[8]A` is not the identity.
4. `R` is an encoding of a point that does not have small order.
5. The bytes of `R` equal the canonical encoding of `[S]B − [k]A`, where `k = SHA-512(R || A || M) mod L`, using the received bytes of `R` and `A`.

Condition 5 is the equation **without** the cofactor. Batch verification MUST NOT be used, because it can give a different answer.

`A` may have mixed order, meaning a small-order component added to a normal key. Such a key is not rejected as such; condition 5 decides.

| Library | How to satisfy the rule |
|---|---|
| libsodium | `crypto_sign_verify_detached` |
| ed25519-dalek (Rust) | `verify_strict`, plus an explicit check of condition 2 |
| Go `crypto/ed25519` | Checks of `A` and `R` before the call |

This table is a convenience. The conditions and the [test vectors](vectors/ed25519.json) decide.

## 5. Public keys

```cddl
public-key = bytes           ; algorithm (1 byte) || key bytes
```

Every key carries its algorithm. The only algorithm defined here is `0x01`, Ed25519, followed by the 32-byte key of RFC 8032. An algorithm whose signature is not 64 bytes long will need a new envelope version.

## 6. Record types

| Type | Longest lifetime, `TTLmax` | Largest wire size |
|---|---|---|
| `id.inception` | Does not expire | 512 bytes |
| `id.delegation` | See CRUST-2 | 512 bytes |
| `id.` followed by anything else | Reserved | — |
| `server.profile` | 30 days | 8192 bytes |
| `server.announce` | 15 minutes | 2048 bytes |
| `hub.announce`, `relay.announce` | 24 hours | 2048 bytes |
| `attest.` followed by anything | 365 days | 2048 bytes |
| `list.head`, `list.entry` | 365 days | 2048 bytes |
| `advisory` | 365 days | 4096 bytes |
| Any other type | 365 days | 8192 bytes |

A day is 86 400 000 ms. The size limit applies to the complete `wire` encoding.

The values are provisional. They are part of record validity, so every verifier MUST use the same ones.

**Unknown types.** A verifier MUST accept a valid record of a type it does not know, under the limits in the last row, and MUST be able to store and forward it.

### Rules for records other than `id.*`

- `signer` MUST be a delegated key, `[1, slot, gen]`. The root key does not sign these records.
- The delegation MUST contain the capability `announce`. The same capability covers all types, including unknown ones. If each type had its own, older software could not judge records of newer types.
- `expires` MUST be greater than `ts`, and `expires − ts` MUST NOT exceed `TTLmax`.

**Deletion records.** A record with `del = true` withdraws the earlier versions with the same replacement key. Its `body` MUST be an empty map. If its type is covered by a row of the table above other than the last, `expires` MUST equal `ts + TTLmax`. This includes every type that starts with `attest.`. For types that fall under the last row, only the general lifetime rule applies, because older and newer software may know different values of `TTLmax`.

Otherwise the contents of `body` do not affect validity. A program that cannot interpret the body of a valid record ignores the contents but does not call the record invalid.

## 7. Verification

A verifier processes a record in the order below and stops at the first failure. The **result code** is that of the step that failed. Identity records branch off after step 6, into the procedures of CRUST-2.

| Step | Check | Result code |
|---|---|---|
| 1 | The wire encoding is at most 8192 bytes long. This is checked before decoding | `too_large` |
| 2 | `wire` is valid under sections 2 and 3.1. `payload` is valid under section 2 and is a map with unsigned integer keys, with an unsigned integer under key 0 | `bad_format` |
| 3 | Field 0 equals 1 | `unsupported_version` |
| 4 | Fields 1 to 10 are present and satisfy section 3.2 | `bad_format` |
| 5 | (a) A type starting with `id.` is one defined in CRUST-2 | `unsupported_version` |
| | (b) The wire encoding is within the size limit of the type | `too_large` |
| | (c) The other rules of the type hold: section 6, or CRUST-2 for identity records | `bad_format` |
| 6 | `net` is the network the verifier belongs to | `wrong_network` |
| 7 | (a) The inception of `subject` is known, and a delegation for `signer.slot` is known | `bad_chain` |
| | (b) The slot is not disputed | `disputed` |
| | (c) `signer.gen` equals the current generation of the slot, the slot is not revoked, the delegation contains `announce`, and `not_before × 1000 ≤ ts ≤ not_after × 1000` | `bad_chain` |
| | (d) The delegated key uses algorithm `0x01` | `unsupported_version` |
| 8 | The signature is valid under section 4 with the delegated key | `bad_signature` |
| 9 | (a) `ts ≤ now + DELTA` | `future_ts` |
| | (b) `expires > now` | `expired` |
| | (c) `now ≤ not_after × 1000` for the signing delegation | `expired` |

A record that passes every step is **valid** at the time `now`. Valid does not mean stored: a Hub may have its own admission limits, and CRUST-3 decides between versions.

Two verifiers with the same identity state (CRUST-2, section 5) and the same `now` MUST reach the same result.

## 8. Open points

These choices were made for this draft and need confirmation during the proof of concept.

| Point | Choice in this draft |
|---|---|
| Limits in sections 2, 3.2 and 6 | Estimates. Real record sizes will be measured |
| One capability, `announce`, for all records other than `id.*` | Chosen so that software of different ages agrees on validity |
| `wrong_network` | New result code, not in the architecture plan |
| Publishers of attestations, lists and advisories | Treated as identities with an inception, like servers and Hubs. Whether a bare key may also be a subject is open |
| Text form of identifiers | Not defined. Test vectors use lowercase hexadecimal |
