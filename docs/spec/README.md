# Protocol specification

> [!NOTE]
> None of these documents has been written yet. They are the main result of [stage P0](../roadmap.md).

The specification, together with its conformance tests, will define the Crustline protocol. If the reference implementation and the specification disagree, the implementation is wrong.

## Planned documents

| Document | Covers | Status |
|---|---|---|
| **CRUST-1** Records | Encoding, envelope, signatures, record types, limits | Planned |
| **CRUST-2** Identity | Creation, delegation, recovery and conflicts | Planned |
| **CRUST-3** Sync | Validity and replacement rules, change log, digests | Planned |
| **CRUST-4** Hub API | Server list, publishing, exchange of Hub addresses, error codes | Planned |
| **CRUST-5** Node Endpoint | Direct queries, sign-in, tokens, ping | Planned |
| **CRUST-6** Player Identity | Player keys, sign-in transcript, attester statements | Planned |
| **CRUST-7** Compatibility | Compatibility descriptor and matching algorithm | Planned |
| **CRUST-8** Updates | TUF profile, release attributes, mirror API | Planned |
| **CRUST-9** Local API | Interface between the node and engine adapters | Planned |
| **CRUST-10** Discovery | Ways to find a first Hub, invitation format | Planned |

## What each document will include

- normative text that does not refer to the reference implementation;
- test vectors;
- conformance tests that treat an implementation as a black box.

A person who has never seen the reference code should be able to build a compatible implementation from these documents alone.
