# 1. Goals, principles and scope

## 1.1 Goal

An open protocol and a reference implementation that connect game servers, multiplayer engines, launchers and independent Hubs, and that keep working after the original developers and all of their infrastructure have disappeared completely.

MVP success criterion: several independent game server owners keep the whole network running, including the catalog, player sign-in and distribution of updates, without a single node belonging to the original developers.

## 1.2 Principles in verifiable form

| Principle | Verifiable requirement |
|---|---|
| Decentralization by design | The full shutdown test ([16.3](16-testing.md#163-full-shutdown-test-of-the-official-infrastructure)) passes as long as independent nodes exist |
| Open Protocol | Compatibility is defined by the normative specification and conformance tests. An implementation written from the specification alone passes the tests |
| Game-agnostic | The core has no fields with game semantics. The main integration test uses a reference test game that is not an existing engine |
| Multi-engine | Servers of at least three different adapters work in one catalog |
| Multi-Hub | A server publishes the same record to N Hubs. The client deduplicates by ServerID |
| Self-Sovereign Identity | Private keys are created and stored only by their owner. The protocol has no "issue an account" operation |
| Zero Trust | Every response is verified. The content of a signed record is treated as untrusted input |
| Backward compatibility | Major versions N and N−1 are supported. Unknown record types are stored and forwarded |
| No vendor lock-in | The protocol does not depend on a particular engine, library, CDN, cloud or app store |
| No single point of failure | The table of residual points of centralization ([18.2](18-open-questions.md#182-residual-points-of-centralization)) contains no mandatory nodes in the path of network operation |
| Permissionless | Running a server, a Hub, a mirror, an attester, a trust list or one's own implementation requires nobody's permission. There is no central registrar |
| Security and privacy by default | Without the owner's explicit choice, the server's address is not published. Player identifiers never reach the network |

## 1.3 Independence of the architecture

**[DECISION]** Crustline is a self-standing infrastructure. Existing engines, launchers and catalogs are considered only as consumers of the open protocol and SDK.

Verifiable consequences:

- No core build depends on the code of any existing multiplayer engine.
- The reference test game is part of the Crustline repository and is used in all mandatory tests. It is a minimal server and client with a room and a participant list, written specifically for testing.
- Adapters for existing engines are separate packages with their own versions and their own publishers.
- Migrating any existing catalog is a separate workstream ([Appendix D](appendix-d-migration.md)) and is not part of the core's acceptance criteria.

## 1.4 What is in scope and what is not

| In scope | Out of scope |
|---|---|
| Identity of servers, Hubs and players | Network synchronization of game state |
| Discovery of servers and Hubs | Game logic |
| Metadata, status, player count | Anti-cheat |
| Compatibility checking and capability negotiation | Format and delivery of game assets and mods |
| Connection authentication | The meaning of roles inside the game |
| Mapping of identifiers to a server's internal account, bans at that level | Game data of the account (characters, inventory). The core stores only the key they are attached to |
| Distribution and installation of updates to Crustline components | Updating the game itself |
| Statements about servers and independent lists | Matchmaking, lobbies, voice |

## 1.5 Conflicting requirements and how they are resolved

| No. | Conflict | Resolution |
|---|---|---|
| C1 | Permissionless versus protection from Sybil attacks and spam | There is no global admission. Each Hub applies local admission and local presentation (section [4.2](04-synchronization.md#42-three-classes-of-rules)) |
| C2 | Untraceability of players versus bans | A ban applies to the server's internal account. There is no cross-server player identifier. Evading a ban with a new account is possible, and this is stated openly ([6.7](06-players.md#67-bans)) |
| C3 | Protection from account theft versus the absence of a central provider | The owner holds the cold secret. Linking several identifiers on a server serves as a recovery path ([6.6](06-players.md#66-identity-mapping-operations)) |
| C4 | Independent Hub policies versus catalog convergence | Convergence is required only between Hubs with the same admission rules. Divergence under different policies is defined as normal ([4.9](04-synchronization.md#49-convergence-and-acceptable-divergence)) |
| C5 | Automatic updates versus a ban on running someone else's code | An update is always the operator's choice. Signature threshold, delay, independent rebuilders (9) |
| C6 | Expiry of update metadata versus operation without the developers | Expiry blocks only the automatic installation of something new. What is installed keeps working, and a known release can still be installed manually ([9.12](09-updates.md#912-expired-metadata-and-long-unavailability)) |
| C7 | Backward compatibility versus cryptographic hygiene | A window of N and N−1. A node may refuse an insecure version |
| C8 | Hiding the server's address versus the absence of a mandatory operator | Anyone can run a relay, including the owner on a separate machine. The relay operator sees the address ([5.4](05-discovery-and-visibility.md#54-protected-mode)) |
| C9 | Minimum effort for the owner versus safe storage of the root | The root is derived from a phrase shown once and is not stored on the node after installation ([3.4](03-records-and-identity.md#34-profile-a-cold-root-mvp)) |
| C10 | Zero Trust versus the first encounter | A first connection without an external anchor is trust on first use. This is shown to the user |

---

Previous: [0. Revision summary](00-revision-summary.md) · [Plan index](README.md) · Next: [2. Architecture](02-architecture.md)
