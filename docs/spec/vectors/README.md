# Test vectors

These files accompany the drafts of [CRUST-1](../crust-1-records.md), [CRUST-2](../crust-2-identity.md) and [CRUST-5](../crust-5-sign-in.md). An implementation conforms to the drafts only if it gives the expected result for every case.

All byte strings are lowercase hexadecimal. All times are Unix milliseconds. The expected results were written from the specification and do not come from the reference implementation.

> [!CAUTION]
> The phrases and keys in these files are public. Never use them for a real identity.

## Files

### `ed25519.json`

An array of single signature checks for CRUST-1, section 4. It covers every encoding of every point of small order, as a key and as `R`.

| Field | Meaning |
|---|---|
| `public_key` | 32 bytes, without the algorithm byte |
| `message` | The message passed to the verification function, without any Crustline label |
| `signature` | 64 bytes |
| `valid` | Expected answer |

### `cbor.json`

An array of single encodings for the profile in CRUST-1, section 2. `cbor` is the encoding, and `valid` says whether the profile permits it.

### `identity.json`

| Field | Meaning |
|---|---|
| `valid` | Derivations from a phrase, `idx` and `net` to the ServerID, with every intermediate value. `inception_wire` is signed with the deterministic algorithm of RFC 8032. An implementation MUST reproduce `inception_payload` and `server_id` |
| `accepted_input` | Text that has to be accepted as a phrase and gives `entropy` |
| `rejected_input` | Text that has to be refused as a phrase |

### `records.json`

An array of scenarios. Each one starts with a verifier that knows no identities.

| Field | Meaning |
|---|---|
| `net` | The network of the verifier |
| `now` | The time of the verifier |
| `steps` | Records to process in this order. Each has `wire`, the expected `result`, and `now` if the time differs for this step |

`result` is `ok` or a result code from the specification. Processing a record again gives the result it has at that moment, so a delegation that is already known gives `ok`. Rules about which version of a record replaces another are not tested here, because they belong to CRUST-3.

### `join.json`

For CRUST-5.

| Field | Meaning |
|---|---|
| `player_keys` | Derivations of `seed` and `public_key` from `secret` and `server_id` (section 5) |
| `attempts` | Signed messages (section 3). `expires` is a decimal string, because it can exceed the integers of JSON libraries. `node_attempt` and `player_attempt` are the encoded attempts. Both signatures are made with the deterministic algorithm of RFC 8032, and an implementation MUST reproduce them |
| `game_attempts` | The same for a sign-in inside the connection of a game (section 7). `channel` follows from `binding` |
| `node_keys` | Steps 1 to 3 of section 4. `known` are the records known before and `shown` those of the node, both in processing order. If `result` is `ok`, `key` is the key of the node, without the algorithm byte |

## Generating the files

The files are written by [`tools/spec-vectors/generate.py`](../../../tools/spec-vectors/generate.py), which contains its own encoder and does not use the reference implementation. It compares every Ed25519 result with libsodium.

```sh
python3 -m venv .venv
.venv/bin/pip install -r tools/spec-vectors/requirements.txt
.venv/bin/python tools/spec-vectors/generate.py
```

Running it again produces identical files.
