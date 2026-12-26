# 17. Rationale for the decisions

## 17.1 Chosen technologies

Every decision is justified by the requirements of Crustline, not by what is used in any existing project. In revision 2.2 the table was brought in line with the final technology choice (`tech/00-recommendation.md`). Specific libraries are named there and are not part of the specification. The normative specification describes formats and behavior. The language and the libraries concern only the reference implementation.

| Area | Decision | Why | What was rejected and why |
|---|---|---|---|
| Record encoding | Deterministic CBOR in a narrow profile ([3.1](03-records-and-identity.md#31-cryptographic-primitives)), RFC 8949, 4.2.1. The `[payload, sig]` envelope ([3.2](03-records-and-identity.md#32-record-envelope)) | An unambiguous byte representation for signing. The profile closes the differences between libraries. A Hub does not re-encode records | JSON with canonicalization: ambiguities of numbers and strings. Protobuf: no normative deterministic encoding. A reference to unfinished drafts of CBOR profiles: too early |
| Record signature | Ed25519 with a strict verification rule ([3.1](03-records-and-identity.md#31-cryptographic-primitives)) | Deterministic signatures, short keys, fast verification, implementations for all platforms. The strict rule makes the verification result the same for everyone | ECDSA P-256 in network records: not used. It is allowed only in update metadata ([9.2](09-updates.md#92-trust-model-tuf)), because the signers' hardware keys support it more reliably. ZIP-215: accepts small-order keys. Post-quantum schemes: the signature is larger than the announcement limit. The algorithm byte allows adding them later |
| Hash and key derivation | SHA-256, HKDF, Argon2id | Standardized, available everywhere | BLAKE3: faster, but with fewer independent implementations. The gain is not needed at the chosen record sizes |
| Transport of the Hub API, synchronization and the node endpoint | **Mandatory:** HTTPS, TLS 1.3 over TCP, HTTP/2; HTTP/1.1 is allowed. **Second path:** HTTP/3 on the same port number, not required for conformance. The path `/crustline/v1/...` is the same for both. Approved in revision 2.2 | HTTP over TCP is mature in all languages, so it does not hinder independent implementations. On the networks of some players either TCP or UDP does not work, and which one is not known in advance (`tech/02-networking.md`, 3.3), so the protocol is not tied to a single transport. Binding an endpoint to an identity ([3.9](03-records-and-identity.md#39-binding-the-transport-to-the-identity)) needs only the other party's certificate | QUIC and HTTP/3 as the main transport (the decision of revision 2.1): HTTP/3 libraries are younger, and some languages have none. A protocol of our own over UDP: violates the rule of not creating our own cryptography |
| Catalog topology | Signed records, Hubs as untrusted caches, pull synchronization | Section [2.2](02-architecture.md#22-comparison-of-topologies) | A pure DHT: vulnerability to Sybil and Eclipse, poor filtering. A federation with trust between Hubs: hidden centralization. |
| Set reconciliation | A change log with a cursor, then digests over 256 buckets | Simple to describe and check. Sufficient for the target scale by the estimate in [14.1](14-scaling.md#141-load-model) | Range-based reconciliation: more efficient with large divergence, but more complex. Postponed until measurements (R-4) |
| Version ordering | The author's time `ts` with the future limit Δ | [17.2](#172-where-this-revision-differs-from-a-literal-reading-of-the-audit), item 5 | A counter without a limit: inflation of the counter is irreversible |
| Root of identity in the MVP | A cold root without rotation | No constructions of our own. The properties are checked with simple tests | Root rotation in the MVP: requires an audit that does not exist yet |
| Delegation generation | Issue time in seconds | Recovery with the phrase without knowing the previous state. A limited retention period for proofs ([4.5](04-synchronization.md#45-identity-records)) | A counter with a step of one: requires knowing the previous value |
| Root rotation after the MVP | Pre-commitment to the next key, modeled on KERI | An existing, described approach with a published specification | The first revision's own scheme: contained a contradiction |
| Updates | TUF, several ordinary signatures with a threshold. Client: an off-the-shelf library behind a narrow interface of our own. Release tool: a separate program on a different code base. The node downloads the files itself | A standard with a described threat model. Different code at the producer and at the verifier lowers the probability of a common error. The client library is young, so it is hidden behind an interface and replaceable (`tech/04-updates.md`, 2) | Threshold cryptography with a shared key: a complex ceremony, no need. A single signing key: a single point of failure and coercion. A TUF implementation of our own: not needed |
| Storage | SQLite, embedded in the program, versions not lower than 3.51.3. A Hub has two files ([11.7](11-protocols-and-data.md#117-hub-data-model)) | One process, transactions, no external service. The system SQLite is not used: old versions have a bug that corrupts the database in WAL mode (`tech/03-storage-crypto.md`, 2.4). Local disk only | An external DBMS by default: contradicts starting with one command. It can be added for large Hubs without changing the protocol |
| Language of the reference implementation | Rust for the node, Hub, updater, launch program and `libcrustline`. **Decided by the project owner** | Memory safety for code that parses untrusted data. One static file. A C ABI for the SDK. Rationale and measurements are in `tech/01-language-sdk.md` | Go: the fallback if check K-1 shows that the team is not ready to maintain Rust code. C++: the risk of memory errors in parsers |
| SDK | A stable C ABI | Can be attached from any engine and language | An SDK in a single high-level language: ties users to a runtime |
| Relay (P7) | An existing standard tunnel, chosen from the results of R-2 | The rule of not creating our own protocols without need | A tunnel of our own before the existing ones have been evaluated |

## 17.2 Where this revision differs from a literal reading of the audit

**1. Protected mode is not on the critical path of the MVP.**

Finding 8 requires three modes to be provided for. Finding 2 does not include the relay in the mandatory composition of the MVP. Finding 11 forbids optional components on the critical path without justification and puts the relay in eighth place.

Decision: all three modes are designed in section [5](05-discovery-and-visibility.md). From the first version the announcement format contains fields for relay addresses, so the arrival of Protected mode does not change the protocol and does not break MVP nodes. Public and Private are implemented in V1, Protected in P7.

Rationale: a relay requires traffic at someone else's expense, protection against abuse and a separate threat model. It adds nothing to the proof the MVP gives. An owner who needs to hide the address before P7 uses Private mode or their own UDP reverse proxy. This limitation is written down explicitly.

Risk of the decision: some owners will postpone a public launch until P7. The risk is accepted.

**2. LTS in the MVP as a mechanism.**

Finding 3 requires the Stable, Beta, Nightly and LTS channels. An LTS line means an obligation to publish security fixes for an old version during an announced period. Before the first stable release no such version exists.

Decision: the channel mechanism is implemented in full, including LTS, and is checked on a test line. The first real LTS line is announced by a decision of the signers after the MVP. The support period is not fixed in the specification, because it is an obligation of people, not a property of the protocol.

**3. A full independent Hub implementation at stage P9.**

Finding 10 requires independent implementations and notes that two languages do not prove independence. Finding 11 puts independent implementations in tenth place.

Decision: [15.6](15-roadmap.md#156-what-counts-as-an-independent-implementation). P0 and the MVP include what proves the sufficiency of the specification at the lowest cost: an independent verifier of records and identity with no shared code, and a minimal client on the public API. A full second Hub implementation is a criterion of P9.

Rationale: a second implementation made before the specification is stable is rewritten with every change to it. The verifier covers the part where divergence between implementations is most dangerous: encoding, signatures, and the identity and replacement rules.

Risk: errors in the synchronization and API parts of the specification may be found only at P9. This is reduced by black-box conformance tests and property tests of the executable model.

**4. Profile B is not in the MVP.**

Finding 5 forbids constructions of our own without an analysis of standards and an audit, and directly suggests a simplified variant. Profile A is that variant.

The limitations of profile A are written down in the table in [3.6](03-records-and-identity.md#36-formal-description-of-the-life-cycle) (rows L10 and L11): compromise of the cold secret cannot be corrected while keeping the ServerID, and loss of the cold secret makes it impossible to renew delegations after they expire. The requirement to keep the ServerID in an admissible recovery is met and is checked by tests R5-3, R5-4, R5-7, R5-11.

**5. The author's timestamp instead of a sequence counter.**

Finding 6 speaks of "sequence conflicts" and "protection against artificial inflation of counters". A literal solution would keep the counter and add a limit on its growth.

Decision: the counter is replaced by the author's time `ts` with the rule `ts ≤ now + Δ`.

Rationale: an unlimited counter cannot be protected from inflation. The holder of a stolen key publishes the maximum value, and the real owner cannot publish anything after recovery. Limiting the growth rate of a counter requires every Hub to remember history and breaks when a database is lost. A time with a future limit is checked without history, and the harm from inflation is bounded by the value of Δ.

The price: a node needs a clock accurate to within minutes. This is already required for TLS and for record expiry. The order by `ts` is not used to resolve trust conflicts: it orders the versions of one author, while conflicting identity records are moved to the `disputed` state ([3.8](03-records-and-identity.md#38-identity-conflicts)).

**6. An identity conflict is not resolved automatically.**

Finding 6 forbids a subjective order of receipt. The first revision used a "first seen" rule. Instead of replacing it with another automatic rule, a conflict of delegations of one generation is declared an objective `disputed` state, the same at all nodes. Any automatic rule for choosing a branch gives an advantage to whoever holds the stolen key and can craft a record to fit the rule. Leaving the state requires an action by the holder of the cold secret.

**7. A threshold signature is understood as a threshold of ordinary signatures.**

Finding 3 requires "threshold signatures". This is implemented as k of n independent signatures according to TUF. The property is the same: one signer cannot publish a release. Threshold cryptography with a split key is not used: it adds a distributed key creation ceremony and a new primitive without giving additional properties for this task.

**8. Self-maintained block lists while bans stay independent of Hubs.**

Finding 4 requires bans that do not depend on a Hub. Ban lists shared between servers remain possible as signed lists (section [10](10-reputation.md), P8), but a server applies them only by its own choice, and they do not replace local bans by IPID.

**9. A mandatory update without remote shutdown (revision 2.1).**

The second audit requires a MANDATORY type and at the same time requires that unavailable sources, an impossible download and installation errors do not turn into a mechanism for remotely shutting down other people's servers.

A strict reading of "mandatory" would mean that a node without the update stops working after some date. Then anyone who can prevent a node from getting the update (a network block, a failure of mirrors, a malicious Hub, an error in the release itself) stops someone else's server. That is precisely remote shutdown, only by the hands of a third party.

Decision: being mandatory is expressed in what the official implementation does by itself, since [0.9](00-revision-summary.md#09-decision-on-important-updates) without asking the owner, and what it tells people, not in stopping ([9.6](09-updates.md#96-channels-thresholds-and-release-types)). The force of the requirement stays with the team in its only legitimate form: ending support for old versions and changing the major protocol version under the general N and N−1 rule.

**10. The exclusive right to release and an open license (revision 2.1).**

The exclusive right is ensured by the fact that the keys of the official repository belong only to the team, and by the name of the official implementation. With an open code license ([19.2](19-governance.md#192-licensing)) other people are entitled to build the code and release it under their own root of trust. This cannot be forbidden by means of the protocol, and forbidding it by means of the license would contradict the first audit's requirement of independent implementations and the right to fork. Nodes of the official implementation do not accept such builds, and that is enough for the purpose of the finding: nobody except the team can update a node that trusts the official root.

**11. Protected is forbidden together with a Hub on one machine (revision 2.1).**

An alternative was considered: the Hub works through the same relay. It was rejected: a Hub itself makes many outgoing connections and accepts incoming ones from everyone, all of this traffic would go through the relay, and an error in any of the paths would reveal the game server's address. The risk is out of proportion to the benefit. A separate machine for the Hub is a simple and verifiable solution.

**12. Downtime instead of migration without stopping (revision 2.1).**

The rationale is given in [9.10](09-updates.md#910-atomic-installation-and-recovery-after-a-failure). The requirements do not call for updating without downtime, and by default an update runs without players. Logging changes and carrying them over to the new schema is the most error-prone part of any migration system, and introducing it without a requirement would mean adding complexity without need.

**13. The delegation generation as a time, and the generation as part of the record version (revision 2.1).**

These are two changes to agreed decisions of revision 2, and both were prompted by findings of the second audit. The first removes the dependence of recovery on knowing the previous generation (finding 4). The second replaces the reset of `hwm` on a key change, which was the most fragile place in the rules, with a version comparison that does not depend on the delivery order (finding 6). Both changes were checked on the model ([4.9a](04-synchronization.md#49a-checking-the-properties-on-adversarial-histories)).

**14. Change of the main transport and of the envelope format (revision 2.2).**

These are changes to agreed decisions of revision 2.1, and each has a technical basis from `tech/00`–`04`.

| Change | Basis |
|---|---|
| HTTP/2 over TCP is mandatory instead of QUIC | Maturity in all languages matters more for independent implementations than a single UDP port. On the networks of some players it is not known in advance which of the two transports works |
| The `[payload, sig]` envelope | Signature verification must not depend on how an encoder reassembles the record |
| Record hash and ServerID from the content without the signature | Different valid signatures of the same content must not give different identifiers and false conflicts |
| Strict Ed25519 verification | Without it condition V2 is not objective, and the convergence of [4.9](04-synchronization.md#49-convergence-and-acceptable-divergence) can be broken by a deliberately crafted record |
| P-256 in update metadata | Support by hardware keys. It does not extend to network records |
| Release type by path | The rule of revision 2.1 could not be checked with an ordinary call to existing clients |

## 17.3 What was kept from the first revision unchanged, and why

| Decision | Why it was kept |
|---|---|
| Self-certifying signed records, a Hub as an untrusted cache | The audit did not dispute it. It removes trust in the catalog |
| Hybrid topology | The audit did not dispute it. The comparison in [2.2](02-architecture.md#22-comparison-of-topologies) remains valid |
| One executable file with three modes | Simple installation. Reduces the number of artifacts in updates |
| Pairwise player identifiers per server | Unlinkability between servers without a third-party service |
| Integration levels L0, L1, L2 | Explicitly kept by finding 9, with the guarantees made more precise |
| Reputation as a local computation by the client from signed facts | There is no global rating to capture |
| The N and N−1 rule | The audit did not dispute it |

---

Previous: [16. Testing](16-testing.md) · [Plan index](README.md) · Next: [18. Open questions, residual centralization and risks](18-open-questions.md)
