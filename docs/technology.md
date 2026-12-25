# Technology

> [!NOTE]
> These choices apply to the reference implementation, which is at an early stage. They have not been tried on production Windows systems, in Docker, inside game engines, or on the range of real networks the project is meant for.

The protocol itself does not depend on a programming language or library. An independent implementation may use anything that follows the [specification](spec/README.md).

## Choices

| Area | Choice | Why |
|---|---|---|
| **Language** | Rust for the node, Hub, updater and client library | Memory safety in code that parses untrusted data, and a C interface that engines can load |
| **Game integration** | Separate `crustd` process with a local HTTP and JSON API | Works with almost any engine and keeps server keys out of the game process |
| **Client library** | `libcrustline`, with a C interface | Usable from many languages and engines |
| **Network** | HTTPS over TLS 1.3 with HTTP/2 | One required path that is simple to implement |
| **Second network path** | HTTP/3, optional | May help where the main path is blocked or stalls. Field tests decide whether it enters the MVP |
| **Record encoding** | Deterministic CBOR ([RFC 8949](https://www.rfc-editor.org/rfc/rfc8949)) in a narrow profile | The same record always has the same bytes, which signatures depend on |
| **Record signatures** | Ed25519 ([RFC 8032](https://www.rfc-editor.org/rfc/rfc8032)) with one strict verification rule | Small, fast and widely available |
| **Storage** | SQLite | No separate database service to install |
| **Updates** | [TUF](https://theupdateframework.io/) with threshold signatures and hardware keys | An established model for untrusted distribution |

### Delivery

| Platform | Format |
|---|---|
| Linux | Single executable with a systemd service |
| Windows | Windows service with an installer |
| Docker | Image containing one version, replaced by its owner |

## Rules that shaped the choices

- **No home-made cryptography.** Standard primitives are used for their standard purpose. Anything beyond that needs an independent review first.
- **Small responses.** Some networks stall a connection after a small amount of data. The catalog uses small pages that can be resumed from another Hub.
- **No single source.** GitHub, Docker Hub or a CDN may be used for convenience, but nothing may depend on only one of them.
- **Two independent verifiers.** Records are to be checked by a second program, in another language and by another developer, written from the specification alone.

## Risks

| Risk | Response |
|---|---|
| The Rust libraries for TUF and HTTP/3 are young | The TUF client sits behind a narrow interface and can be replaced. HTTP/3 is not required. |
| Ed25519 libraries disagree on unusual signatures | The specification will define one strict rule, supported by test vectors |
| The team's experience with Rust has not been tested on this project | The first proof-of-concept check covers this. Go is the fallback. |

## What the proof of concept has to check

| Check | What it decides |
|---|---|
| Future maintainers build a small record service in Rust | Whether Rust stays |
| Rust and TypeScript programs verify the same records | The record format and signature rule |
| An older Hub passes on unknown fields and types unchanged | The record envelope |
| Clients in two languages verify a node's key from its certificate | Sign-in without a certificate authority |
| On a test bench, UDP is blocked, TCP is blocked, or a response stalls | Whether the client switches to another path or Hub by itself |
| Two synchronization methods are compared on 10,000 records | The final synchronization rules |
| Two people build the same executable on different machines | Whether each signer can verify a release independently |
| Two people sign a release with hardware keys, and a node installs it from an independent Hub | The update design |

### Postponed network field test

Fetching catalog pages and release files over home and mobile networks in several countries is not a condition of the proof of concept. The project owner has postponed it. Until it is done, HTTP/3 stays behind a build flag. If it has not been done by the MVP, the MVP ships with HTTP/2 only. The test also has to confirm where update sources are needed, before the update system passes its gate.

The plan lists [all checks and their criteria](plan/15-roadmap.md#150-early-proof-of-concept).

## Open questions

- **L2 key export.** Sign-in at [level L2](architecture.md#engine-integration) needs key export from the game's encrypted connection. No public interface for this was found in .NET, and an engine may not encrypt its connection or give access to it. This has to be checked on a chosen engine before L2 work begins.
- **Licenses.** The main licenses are [decided](../LICENSING.md). A patent pledge for the specification and the license of the reference test game still have to be confirmed.
