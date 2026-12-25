# Licensing

The Crustline node and Hub are licensed under the [Apache License 2.0](LICENSE). The table shows the license chosen for each part and what is still proposed.

| Part | License | Status |
|---|---|---|
| **Node and Hub** | Apache-2.0 | **Decided** |
| **SDK** (`libcrustline` and language bindings) | MIT or Apache-2.0, at the recipient's choice | **Decided** |
| **Protocol specification and test vectors** | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) | **Decided** |
| **Patent pledge for the specification** | A promise not to assert patents against implementations | Proposed |
| **Conformance tests** | Apache-2.0 | **Decided** |
| **Reference test game** | Apache-2.0 | Proposed |

A proposed license grants no rights until it is confirmed and this table is updated. The [LICENSE](LICENSE) file contains the text of Apache-2.0 and applies to the parts for which that license is decided. The MIT text will be added together with the SDK code.

Parts that are not in the table, such as the independent verifier, the tools and the other documentation, have no license yet.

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
