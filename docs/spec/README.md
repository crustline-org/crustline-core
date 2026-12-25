# Protocol specification

> [!NOTE]
> The specification is at an early stage. CRUST-1, CRUST-2 and CRUST-5 exist as partial drafts for the proof of concept and may change at any time. The complete specification is the main result of [stage P0](../roadmap.md).

The specification, together with its conformance tests, will define the Crustline protocol. If the reference implementation and the specification disagree, the implementation is wrong.

## Documents

| Document | Covers | Status |
|---|---|---|
| [**CRUST-1** Records](crust-1-records.md) | Encoding, envelope, signatures, record types, limits | Partial draft |
| [**CRUST-2** Identity](crust-2-identity.md) | Creation, delegation, recovery and conflicts | Partial draft |
| **CRUST-3** Sync | Validity and replacement rules, change log, digests | Planned |
| **CRUST-4** Hub API | Server list, publishing, exchange of Hub addresses, error codes | Planned |
| [**CRUST-5** Node Endpoint](crust-5-sign-in.md) | Direct queries, sign-in, tokens, ping | Partial draft: sign-in only |
| **CRUST-6** Player Identity | Player keys, sign-in transcript, attester statements | Planned |
| **CRUST-7** Compatibility | Compatibility descriptor and matching algorithm | Planned |
| **CRUST-8** Updates | TUF profile, release attributes, mirror API | Planned |
| **CRUST-9** Local API | Interface between the node and engine adapters | Planned |
| **CRUST-10** Discovery | Ways to find a first Hub, invitation format | Planned |

The drafts come with [test vectors](vectors/README.md).

## What each document will include

- normative text that does not refer to the reference implementation;
- test vectors;
- conformance tests that treat an implementation as a black box.

A person who has never seen the reference code should be able to build a compatible implementation from these documents alone.

## License

The specification and its test vectors are licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), with a [patent pledge](../../LICENSING.md#patent-pledge) for implementations.
