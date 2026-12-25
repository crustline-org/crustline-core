# Independent verifier

A verifier of Crustline records and identity in TypeScript. It exists to test the specification: it was written from [CRUST-1](../docs/spec/crust-1-records.md) and [CRUST-2](../docs/spec/crust-2-identity.md) alone, without reading the reference implementation or the generator of the test vectors. If it disagrees with the reference implementation, either one of them is wrong or the text can be read in two ways.

> [!IMPORTANT]
> To keep it independent, do not port code from the Rust crates or from `tools/spec-vectors`. Where the text is unclear, change the text first.

It is a testing tool, not a library for applications.

## Running

Node.js 22.18 or later runs the TypeScript sources directly, so there is no build step.

```sh
npm ci
npm run check   # type check
npm test        # own tests and all vectors from docs/spec/vectors
```

## Comparing with another implementation

`src/cli.ts` reads one hexadecimal wire record per line and prints `ok` or the [result code](../docs/spec/crust-1-records.md#7-verification) for each.

```sh
node src/cli.ts --net 0102030405060708 --now 1800000000000 < records.txt
```

| Rule | Behaviour |
|---|---|
| **State** | Identity records are remembered from line to line. Put an inception and a delegation first to reach the later steps |
| **Time** | `--now` sets a fixed time. Without it the system clock is used |
| **Empty line** | A record of zero bytes, which gives `bad_format` |
| **Line that is not hexadecimal** | An error in the input and not a verdict: the program stops with exit code 2 |

## Structure

| File | Specification |
|---|---|
| [`src/cbor.ts`](src/cbor.ts) | CRUST-1, section 2: the CBOR profile |
| [`src/record.ts`](src/record.ts) | CRUST-1, sections 3 and 6, and steps 1 to 5 of section 7 |
| [`src/ed25519.ts`](src/ed25519.ts) | CRUST-1, section 4, by libsodium |
| [`src/identity.ts`](src/identity.ts) | CRUST-2, sections 1 to 3: phrase, keys, inception, ServerID |
| [`src/verifier.ts`](src/verifier.ts) | CRUST-1, section 7, from step 6, and CRUST-2, sections 3 to 5 |

## Readings of the draft

The draft leaves these points open. The verifier has to choose one reading of each, and the vectors do not test any of them.

| Point | Reading used here |
|---|---|
| An undefined `id.*` type with a non-empty `must` | `unsupported_version`: the rule that identity records have an empty `must` is checked in step 5(c), not in step 4 |
| A third delegation of a disputed generation that arrives again | `ok`. All record hashes of the generation are kept. A verifier that discards all but two would answer `disputed` |
| State past its retention time | Kept. A verifier that drops it would answer `bad_chain` instead of `expired` |
| Deletion of an `attest.*` record | The type has its own row in the table of types, so `expires` equals `ts + TTLmax` |
| "ASCII whitespace" in a phrase | Tab, line feed, form feed, carriage return and space, without the vertical tab |

## Third-party data

`src/bip39-english.txt` is the English word list of [BIP-39](https://github.com/bitcoin/bips/blob/master/bip-0039.mediawiki) (MIT license), unchanged. Its hash is given in CRUST-2 and checked by the tests.
