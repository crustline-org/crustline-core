# Licensing

The Crustline node and Hub are licensed under the [Apache License 2.0](LICENSE). Licenses for the other parts have been proposed but not confirmed.

| Part | License | Status |
|---|---|---|
| **Node and Hub** | Apache-2.0 | **Decided** |
| **SDK** (`libcrustline` and language bindings) | MIT or Apache-2.0, at the recipient's choice | Proposed |
| **Protocol specification and test vectors** | CC BY 4.0, with a pledge not to assert patents against implementations | Proposed |
| **Conformance tests** | Apache-2.0 | Proposed |
| **Reference test game** | Apache-2.0 | Proposed |

A proposed license grants no rights until it is confirmed and this table is updated. The [LICENSE](LICENSE) file currently applies to the node and Hub only.

## Why Apache-2.0 for the node and Hub

- Games and hosting providers can use the code, including in commercial products.
- The license includes a patent grant from contributors.
- Closed-source versions of the Hub are allowed. This is an accepted consequence of the choice.

A modified build cannot pass as an official release, because official releases need the team's signing keys. The license does not grant rights to use the project's names or trademarks.

## Why these proposals for the other parts

- **SDK.** A choice of MIT or Apache-2.0 is common for Rust libraries. The MIT option also suits games under GPLv2, which Apache-2.0 alone is not compatible with.
- **Specification.** Anyone should be able to read it and write an independent implementation without asking permission.
- **Conformance tests and test game.** Authors of other implementations need to be able to run them freely.

## Code from other projects

Code under a copyleft license can be brought into the node or Hub only with the consent of all of its authors. The prototype is being written from scratch.
