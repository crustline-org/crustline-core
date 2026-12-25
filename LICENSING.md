# Licensing

The Crustline node and Hub are licensed under the [Apache License 2.0](LICENSE). The table shows the license of each part. The project owner confirmed all of them on 2026-12-25.

| Part | License |
|---|---|
| **Node and Hub**, including the updater | Apache-2.0 |
| **SDK** (the library [`crustline-sdk`](crates/crustline-sdk/README.md) and language bindings) | MIT or Apache-2.0, at the recipient's choice |
| **Protocol specification and test vectors** | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), with the [patent pledge](#patent-pledge) below |
| **Conformance tests** | Apache-2.0 |
| **Reference [test game](test-game/README.md)** | Apache-2.0 |
| **Independent verifier, release tool and other tools** | Apache-2.0 |
| **Documentation**, except the specification | Apache-2.0 |

The [LICENSE](LICENSE) file contains the text of Apache-2.0. The [MIT text](crates/crustline-sdk/LICENSE-MIT) is beside the code of the SDK. Files taken from other projects keep their own licenses, which are named next to them.

## Patent pledge

The Crustline project owner will not assert patent claims against anyone for implementing the Crustline protocol specification.

## Why Apache-2.0 for the node and Hub

- Games and hosting providers can use the code, including in commercial products.
- The license includes a patent grant from contributors.
- Closed-source versions of the Hub are allowed. This is an accepted consequence of the choice.

A modified build cannot pass as an official release, because official releases need the team's signing keys. The license does not grant rights to use the project's names or trademarks.

## Why these licenses for the other parts

- **SDK.** A choice of MIT or Apache-2.0 is common for Rust libraries. The MIT option also suits games under GPLv2, which Apache-2.0 alone is not compatible with.
- **Specification.** Anyone should be able to read it and write an independent implementation without asking permission.
- **Conformance tests and test game.** Authors of other implementations need to be able to run them freely.

## Code from other projects

Code from another project can be brought into Crustline only if all of its authors agree to the license of the part it goes into.
