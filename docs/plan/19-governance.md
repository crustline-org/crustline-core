# 19. Governance, licensing and the right to fork

## 19.1 Principles

- **The protocol is defined by the normative specification together with the conformance tests**, not by any implementation.
- **There is no central registrar.** Identifiers of games, engines, adapters and record types are chosen by their authors. Collisions are excluded by the format: an identifier either is a hash of the publisher's public key or starts with it.
- **The right to fork.** Anyone can create a network with their own network identifier, their own Hub list and their own update root. Checked by test R10-4.
- **Nobody is obliged to update.** The N and N−1 rule gives time. An operator chooses the update root themselves.
- **Protocol changes** are proposed openly as numbered proposals. A change is accepted when there is specification text, test vectors and conformance tests. Until P9 the decision procedure belongs to the specification authors; at P9 it is handed over to a group that includes independent operators and implementation authors. The composition and rules of this group are an open question of stage P9, not part of the protocol.
- **Only the protocol is handed over.** Governance is divided into five areas ([9.1a](09-updates.md#91a-five-separate-areas-of-control)). Handing over governance of the open protocol to the community hands over neither the official implementation nor the signing keys of official releases: they stay with the original team. The group governing the protocol cannot publish an official release, and the team cannot change the protocol on its own after the handover.
- **The official implementation follows the protocol, it does not define it.** If the official implementation diverges from the specification, that is an error of the implementation ([15.6](15-roadmap.md#156-what-counts-as-an-independent-implementation)).

## 19.2 Licensing

**[DECIDED by the project owner on 2026-12-25.]** Hub and node: Apache-2.0. SDK: MIT or Apache-2.0 at the recipient's choice. Specification: CC BY 4.0. Conformance tests: Apache-2.0. Two rows remain proposals: the pledge not to assert patent claims and the license of the test game (question Q-1).

| Object | License | Why |
|---|---|---|
| Normative specification and test vectors | **CC BY 4.0. Decided.** Proposal, awaiting confirmation: a pledge not to assert patent claims against implementations | Independent implementations are impossible without the right to read and implement |
| Conformance tests | **Apache-2.0. Decided** | Must be runnable by anyone against anything |
| Reference implementation: Hub and node | **Apache-2.0. Decided** | The code can be used in games and by hosting providers. The patent clause protects users. A consequence accepted with this choice: closed versions of the Hub based on this code are allowed. Such a build cannot be passed off as an official release without the team's keys ([9.1a](09-updates.md#91a-five-separate-areas-of-control)), and the name is protected separately by trademark rules ([19.3](#193-what-belongs-to-whom)) |
| SDK | **MIT or Apache-2.0 at the recipient's choice. Decided** | Common practice for Rust libraries. Suitable for games under GPLv2, with which Apache-2.0 alone is incompatible |
| Reference test game | Proposal: Apache-2.0 | Used in tests of third-party implementations |

Rejected: a copyleft license for the SDK. It hinders embedding in closed game clients and thereby contradicts the goal of universality. Copyleft for the Hub would protect against closed forks but would complicate participation by commercial hosting providers. The project owner chose Apache-2.0. Moving to a stricter license later for new versions is possible; taking back the rights to code already released is not.

Code from the owner's other projects may be used in the reference implementation at the owner's decision. There are two conditions: no mention of the previous project remains in Crustline's code, documentation and names, and the code carried over has no other authors whose consent to the new license has not been obtained.

A closed license for the specification or the reference implementation is incompatible with the independence requirements (finding 10) and with the goal of the project. If the rights holder chooses one, the plan in its current form cannot be carried out, and this must be decided before P1 starts.

## 19.3 What belongs to whom

| Object | Owner |
|---|---|
| A server's identity, its records, its database of players and bans | The server owner |
| A player's keys and account | The player |
| The catalog of a particular Hub and its admission policy | The Hub operator |
| The official implementation and the signing keys of its releases | The original development team. The node operator decides whether to trust this root |
| The update repository of an independent implementation | Its authors |
| The specification | Nobody exclusively. An open license. Governance according to [19.1](#191-principles) |

---

Previous: [18. Open questions, residual centralization and risks](18-open-questions.md) · [Plan index](README.md) · Next: [Appendix A. What is confirmed and what was not checked](appendix-a-verification.md)
