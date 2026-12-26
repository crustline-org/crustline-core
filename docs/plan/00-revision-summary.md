# 0. Revision summary

## 0.1 What has been kept

The core concept of the first revision is unchanged:

- Trust is tied to keys. Everything distributed over the network is a signed, self-contained record.
- A Hub is an untrusted store, index and relay of records. Anyone can run a Hub.
- Hybrid topology: records, Hubs with pull synchronization and address exchange, and a direct query to the server as the final source of information about it.
- A server is identified by a key, not by an address, and does not belong to any Hub.
- By default, a player presents a separate key to each server.
- Three levels of engine integration: L0, L1, L2.
- Updates follow the TUF model. The operator chooses the channel, the policy and the root of trust.
- Reputation is computed locally from signed statements. There is no global score.

## 0.2 What has changed in substance

| Area | Revision 1 | Revision 2 | Reason |
|---|---|---|---|
| MVP | A catalog without a center. Players, updates and Full Node later | Five vertical slices: network, synchronization and Full Node, player identity, updates, minimal SDK. Each has its own gate | Findings 2, 11 |
| Updates | A stage after the network | Designed in P0, first signature with the first binary, full implementation in the MVP | Finding 3 |
| Root rotation | Required signatures from both the old and the new key | Requires only the next key, committed to in advance. The MVP uses a simplified profile with a cold root | Finding 5 |
| Ordering of record versions | An author's counter with no upper bound | An author's timestamp with an objective upper bound on the verifier's side | Finding 6, protection against counter inflation |
| Disputed chains | Preference for the branch seen first | An objective "disputed" state with no automatic choice | Finding 6 |
| Hub policy and convergence | Not separated | Three classes of rules: objective validity, local admission, local presentation. Convergence is defined formally | Finding 6 |
| Address publication | Public address by default | Three modes: Public, Private, Protected. Nothing is published without an explicit choice | Finding 8 |
| Compatibility | Intersection of tags | A structured descriptor and three outcomes: compatible, incompatible, unknown | Finding 9 |
| Bans and accounts | Tied to the player's key | An internal player identifier on the server and a formal mapping of identifiers | Finding 4 |
| Existing Hub | A section in the main text that influenced the reasoning | A separate workstream in [Appendix D](appendix-d-migration.md). No core decision relies on it | Finding 10 |
| Second implementation | "Two languages" as a sign of independence | Independence is defined through the specification and tests, with no shared code | Finding 10 |

## 0.3 Mapping of first-audit findings to sections

| No. | Finding | Where addressed | Tests |
|---|---|---|---|
| 1 | Exclusion of the components named in finding 1 | Absent from the entire document | Check R1-1 |
| 2 | Revision of the MVP | [15.1](15-roadmap.md#151-what-the-mvp-must-prove), [15.2](15-roadmap.md#152-cross-cutting-tracks-that-run-from-the-very-beginning) | Gates V1…V5 and the MVP gate, [16.3](16-testing.md#163-full-shutdown-test-of-the-official-infrastructure), [16.4](16-testing.md#164-acceptance-run-on-a-real-network) |
| 3 | Update system | All of 9, 15 (P0 and slice V4) | U-1…U-12, R3-1…R3-17 |
| 4 | Identity Mapping and bans | [6.5](06-players.md#65-identity-mapping-the-model), [6.6](06-players.md#66-identity-mapping-operations), [6.7](06-players.md#67-bans) | R4-1…R4-13 |
| 5 | Key recovery | [3.3](03-records-and-identity.md#33-node-key-model)–[3.8](03-records-and-identity.md#38-identity-conflicts), [6.2](06-players.md#62-basic-player-key-profile-mvp)–[6.4](06-players.md#64-advanced-profile-p6-only-after-the-audit) | R5-1…R5-12 |
| 6 | Formalization of synchronization | All of 4 | R6-1…R6-25 |
| 7 | Extension of the Threat Model | [13.3](13-threat-model.md#133-threats-added-in-the-second-revision), [13.5](13-threat-model.md#135-common-protection-of-outgoing-connections) | R7-1…R7-16 |
| 8 | Protection of IP addresses | [5.3](05-discovery-and-visibility.md#53-three-server-visibility-modes), [5.4](05-discovery-and-visibility.md#54-protected-mode), [5.5](05-discovery-and-visibility.md#55-nat) | R8-1…R8-15 |
| 9 | Compatibility checking | [7.3](07-adapters.md#73-compatibility-descriptor), [7.4](07-adapters.md#74-no-automatic-loading-of-adapter-code), [7.1](07-adapters.md#71-integration-levels-and-their-guarantees) | R9-1…R9-8 |
| 10 | Independence of the architecture | [1.3](01-goals.md#13-independence-of-the-architecture), [15.6](15-roadmap.md#156-what-counts-as-an-independent-implementation), 19, [Appendix D](appendix-d-migration.md) | R10-1…R10-5 |
| 11 | Revision of the Roadmap | [15.2](15-roadmap.md#152-cross-cutting-tracks-that-run-from-the-very-beginning)–[15.5](15-roadmap.md#155-gono-go-gates) | Gates in [15.5](15-roadmap.md#155-gono-go-gates) |
| 12 | Testing and acceptance criteria | All of 16 | [16.2](16-testing.md#162-main-integration-test) (main test), [16.3](16-testing.md#163-full-shutdown-test-of-the-official-infrastructure) (shutdown), [16.7](16-testing.md#167-scenarios-by-stage) (mapping to stages) |
| 13 | Requirements for the document | 0, [17.2](17-rationale.md#172-where-this-revision-differs-from-a-literal-reading-of-the-audit), Appendices A and E | Check R13-1 |

## 0.4 Where the audit was accepted with clarifications

The findings of the first audit were not accepted blindly. In four places the decision differs from a literal reading. The full reasoning is in section [17.2](17-rationale.md#172-where-this-revision-differs-from-a-literal-reading-of-the-audit). Deviations from the second audit are listed in [0.7](#07-where-the-second-audit-was-accepted-with-clarifications).

1. **Protected mode is not on the MVP's critical path.** The second audit confirmed this. The record format supports it from the first version, and the Public and Private modes are part of the MVP, while relays themselves are implemented at stage P7. Reason: a relay is an optional component with a high cost, and finding 11 forbids putting such components on the critical path without justification.
2. **The LTS channel is implemented in the MVP as a mechanism.** A real LTS line cannot exist before the first stable release. The MVP verifies that the channel mechanism works on a test line.
3. **A complete independent Hub implementation is not part of the MVP.** The MVP includes the normative specification, conformance tests and an independent verifier written from the specification alone. A complete independent implementation is a condition of stage P9. Reason: a second implementation costs about as much as the first.
4. **The profile with root rotation is not part of the MVP.** The MVP includes a simplified profile with a cold root. Finding 5 explicitly allows this.

## 0.5 What cannot be solved technically

These limits are not defects. They follow from the nature of the problem.

- A client without a single address obtained from outside cannot find the network.
- Losing every copy of a key and the cold secret is irreversible.
- A server reports its own player count. It cannot be verified without tracking players.
- A banned player's new account with a new key, a new third-party account and a new address cannot be detected.
- Important updates give the threshold group of signers the ability to run code on every node of the official implementation ([0.9](#09-decision-on-important-updates)).
- After the signers disappear, no new release can be created under the previous root of trust. Only a new root of another group is possible, which each operator accepts individually and which is not official.
- A signature confirms the author of a record, but not the author's honesty or the safety of the content.
- Protected mode hides the server's address from players and the catalog, but not from the relay operator, the hosting provider and the networks on the path. It does not provide anonymity and does not guarantee protection from DDoS. An address published earlier remains known.
- Only the original team can issue official releases of the official implementation. If it stops working, there will be no new official releases.
- The L1 sign-in token is a bearer token: a stolen token can be used by another person.
- A Hub whose neighbors all belong to an attacker may accept a delegation that has been replaced but has not yet expired.

## 0.6 Revision 2.1: mapping to second-audit findings

Revision 2.1 is a copy of revision 2 with targeted changes. Sections not named in the table did not change, apart from corrected references and test numbers.

| No. | Second-audit finding | Where addressed | Tests and criteria |
|---|---|---|---|
| 1 | Control of official updates: the team's exclusive right, five areas of control, the types REGULAR, MANDATORY and CRITICAL, a policy chosen at installation (since [0.9](#09-decision-on-important-updates) only for REGULAR), signed attributes, thresholds per channel, no remote shutdown | [9.1](09-updates.md#91-properties-that-must-always-hold) (U-I, U-J), [9.1a](09-updates.md#91a-five-separate-areas-of-control), [9.2](09-updates.md#92-trust-model-tuf), [9.6](09-updates.md#96-channels-thresholds-and-release-types), [9.7](09-updates.md#97-operator-policy), [9.8](09-updates.md#98-compatibility-check-before-installation), [19.1](19-governance.md#191-principles), [19.3](19-governance.md#193-what-belongs-to-whom), [18.2](18-open-questions.md#182-residual-points-of-centralization) | R3-12, U-4, U-8, gate P0 |
| 2 | Independent releases: scenarios A and B, distribution of fresh metadata without transferring authority | [9.5a](09-updates.md#95a-distributing-fresh-metadata-without-transferring-authority), [9.14](09-updates.md#914-issuing-new-releases-without-the-official-infrastructure), [9.2](09-updates.md#92-trust-model-tuf) (keys are not tied to infrastructure), [16.3](16-testing.md#163-full-shutdown-test-of-the-official-infrastructure) | U-11, U-12, R3-16, E8, E10 |
| 3 | Formalization of Public, Private and Protected. Hiding the real address | [5.3](05-discovery-and-visibility.md#53-three-server-visibility-modes) (formal rules, structures of the first version, previously published address), all of [5.4](05-discovery-and-visibility.md#54-protected-mode), [5.5](05-discovery-and-visibility.md#55-nat) | R8-8 at V1, R8-9…R8-15 at P7 |
| 4 | ServerID recovery | [3.3](03-records-and-identity.md#33-node-key-model) (generation as time), [3.4](03-records-and-identity.md#34-profile-a-cold-root-mvp), [3.4a](03-records-and-identity.md#34a-serverid-recovery-what-exactly-is-needed), [3.6](03-records-and-identity.md#36-formal-description-of-the-life-cycle) (L7), [3.7](03-records-and-identity.md#37-protection-against-rollback-after-restoring-from-a-backup) | R5-12, E4 |
| 5 | Safe updates and data migration | [9.10](09-updates.md#910-atomic-installation-and-recovery-after-a-failure), [9.11](09-updates.md#911-migration-of-local-databases-rollback-and-preservation-of-new-records), [9.11a](09-updates.md#911a-updating-the-updater-the-launch-program-and-emergency-recovery), [9.6](09-updates.md#96-channels-thresholds-and-release-types) (mandatory releases do not bypass checks) | R3-11, R3-13, R3-14, U-5, U-6 |
| 6 | Corrections to synchronization | [4.1](04-synchronization.md#41-notation)–[4.6](04-synchronization.md#46-expiry-deletion-and-tombstones), [4.7a](04-synchronization.md#47a-protection-against-rollback-of-the-system-clock), [4.8](04-synchronization.md#48-synchronization-mechanisms), [4.9a](04-synchronization.md#49a-checking-the-properties-on-adversarial-histories), [4.10](04-synchronization.md#410-recovery) | R6-17…R6-21. Model result in [4.9a](04-synchronization.md#49a-checking-the-properties-on-adversarial-histories) |
| 7 | Authorization and Identity Mapping | [6.5](06-players.md#65-identity-mapping-the-model) (invitation, attester namespace), [6.6](06-players.md#66-identity-mapping-operations) (atomicity, merging), [6.8](06-players.md#68-protection-against-replay-and-relaying-at-sign-in), [6.9](06-players.md#69-attesters), [7.1](07-adapters.md#71-integration-levels-and-their-guarantees), [11.6](11-protocols-and-data.md#116-one-time-sign-in-token-l1), T-29 | R4-10…R4-13, R7-9 |
| 8 | Common protection of outgoing connections | [13.5](13-threat-model.md#135-common-protection-of-outgoing-connections), [9.5a](09-updates.md#95a-distributing-fresh-metadata-without-transferring-authority), [5.4](05-discovery-and-visibility.md#54-protected-mode) | R7-16 |
| 9.1 | Standard update and emergency offline installation | [9.12](09-updates.md#912-expired-metadata-and-long-unavailability), [9.12a](09-updates.md#912a-standard-update-and-emergency-offline-installation), [9.7](09-updates.md#97-operator-policy) (parameter removed) | R3-15, U-9 |
| 9.2 | Contradiction between V4 and V5 in R3-9 | [16.6](16-testing.md#166-tests-for-the-findings-of-the-second-revision): R3-9 split into R3-9 (V4) and R3-10 (V5). Gates V4 and V5 | — |
| 9.3 | Adapters for a single test game do not prove engine compatibility | S-9, gate V5, gate P9, [16.7](16-testing.md#167-scenarios-by-stage) | R9-8 |
| 9.4 | Remaining mentions of excluded components | Removed from [0.2](#02-what-has-changed-in-substance), [17.1](17-rationale.md#171-chosen-technologies) and [Appendix E](appendix-e-changes.md). The search check is described in [Appendix A](appendix-a-verification.md) | R1-1 |
| 9.5 | References between sections, tests and stages | Checked automatically, result in [Appendix A](appendix-a-verification.md) | R13-1 |
| 10 | Early Proof of Concept | [15.0](15-roadmap.md#150-early-proof-of-concept), [15.3](15-roadmap.md#153-stages), [15.4](15-roadmap.md#154-dependencies), gate P0 | E1–E10 |
| 11 | Summary: keep revision 2, a mapping table, reasons for deviations, no needless complexity | This table, [0.7](#07-where-the-second-audit-was-accepted-with-clarifications), [17.2](17-rationale.md#172-where-this-revision-differs-from-a-literal-reading-of-the-audit) (items 9–13), [Appendix E](appendix-e-changes.md) | — |

## 0.7 Where the second audit was accepted with clarifications

1. **A "mandatory" update does not stop a node that has not installed it.** The MANDATORY type is implemented as an installation without asking the owner ([0.9](#09-decision-on-important-updates)), a release that cannot be skipped, and a signed lower bound on supported versions. A node that has not installed such a release keeps working. Reason: the same finding requires that an inability to download or an installation error must not become a remote shutdown mechanism. The two requirements are compatible only in this reading ([9.6](09-updates.md#96-channels-thresholds-and-release-types), [17.2](17-rationale.md#172-where-this-revision-differs-from-a-literal-reading-of-the-audit) item 9).
2. **The exclusive right to release is enforced by keys and name, not by prohibition.** It is technically impossible to stop other people from releasing a build under another root of trust. What can be guaranteed is that nodes of the official implementation will not accept it ([9.1a](09-updates.md#91a-five-separate-areas-of-control)).
3. **Combining Protected and Full Node on one machine is forbidden rather than "protected".** The audit asks for protection against address disclosure through such a Full Node. By its nature a Hub publishes an address and connects to its neighbors itself, so the only reliable protection is for the node to refuse to run in this configuration ([5.4](05-discovery-and-visibility.md#54-protected-mode), item 6).
4. **Migration is performed with a short downtime, without logging changes during the switchover.** The audit suggests either blocking writes or logging. Blocking was chosen: the node is stopped between the snapshot and the switchover. A change log is kept only during the trial period and is needed for the fallback rollback ([9.10](09-updates.md#910-atomic-installation-and-recovery-after-a-failure), [9.11](09-updates.md#911-migration-of-local-databases-rollback-and-preservation-of-new-records)).
5. **The synchronization properties have been checked on a model, not proven.** The check on adversarial histories was run on an executable model of the rules and led to one correction. A formal proof and verification of the implementation remain tasks for P0 and V2 ([4.9a](04-synchronization.md#49a-checking-the-properties-on-adversarial-histories)).
6. **Convergence is conditional.** The check showed that without author rule A1 the convergence property is violated. The rule has been added. For a subject whose current key has been stolen, convergence is not guaranteed until the key is replaced ([4.6](04-synchronization.md#46-expiry-deletion-and-tombstones), [4.9a](04-synchronization.md#49a-checking-the-properties-on-adversarial-histories)).

## 0.8 Revision 2.2: mapping to the technology-choice changes

Source of the changes: `tech/00-recommendation.md`, section 4. List A has been approved by the project owner in full. Lists B and C have been added to the text as decisions, with the stage by which they must be completed.

**List A: before the first line of code.**

| No. | Change | Where applied |
|---|---|---|
| 1 | Strict Ed25519 verification rule | [3.1](03-records-and-identity.md#31-cryptographic-primitives), condition V2 in [4.2](04-synchronization.md#42-three-classes-of-rules), [17.1](17-rationale.md#171-chosen-technologies). Test R6-23, check K-2 |
| 2 | Envelope `[payload, sig]`, record hash over `payload` | [3.2](03-records-and-identity.md#32-record-envelope), [4.1](04-synchronization.md#41-notation), [3.5](03-records-and-identity.md#35-profile-b-root-rotation-with-prior-commitment-after-the-audit) (`prev`). Check K-3 |
| 3 | Narrow CBOR profile | [3.1](03-records-and-identity.md#31-cryptographic-primitives), condition V1 in [4.2](04-synchronization.md#42-three-classes-of-rules), [17.1](17-rationale.md#171-chosen-technologies) |
| 4 | ServerID from the inception without its signature. HKDF from the entropy of the phrase | [3.3](03-records-and-identity.md#33-node-key-model) (diagram), [3.4](03-records-and-identity.md#34-profile-a-cold-root-mvp), [3.4a](03-records-and-identity.md#34a-serverid-recovery-what-exactly-is-needed), glossary |
| 5 | HTTP/2 over TCP is required, HTTP/3 is the second path | [17.1](17-rationale.md#171-chosen-technologies), [3.9](03-records-and-identity.md#39-binding-the-transport-to-the-identity), [11.3](11-protocols-and-data.md#113-hub-api) |
| 6 | `sync/log` returns headers. Announcements are not regularly compared by buckets | [4.8](04-synchronization.md#48-synchronization-mechanisms), [4.10](04-synchronization.md#410-recovery), [4.11](04-synchronization.md#411-network-partitions), [11.3](11-protocols-and-data.md#113-hub-api). The second part was conditional until K-6 and became final after it ([4.8](04-synchronization.md#48-synchronization-mechanisms)). Tests R6-22, R6-24 |
| 7 | Each role has its own path, and the release type follows from the path | [9.2](09-updates.md#92-trust-model-tuf), [9.6](09-updates.md#96-channels-thresholds-and-release-types), [9.8](09-updates.md#98-compatibility-check-before-installation). Test R3-12 |
| 8 | ECDSA P-256 in update metadata | [3.1](03-records-and-identity.md#31-cryptographic-primitives), [9.2](09-updates.md#92-trust-model-tuf), [17.1](17-rationale.md#171-chosen-technologies) |
| 9 | Technology checks in the PoC | [15.0](15-roadmap.md#150-early-proof-of-concept), [15.3](15-roadmap.md#153-stages), gate P0. Field test K-5 has been taken out of the PoC conditions by decision of the project owner |

**List B: before the corresponding slice.**

| No. | Change | Where applied | Due |
|---|---|---|---|
| 10 | New `log_id` after an unclean Hub shutdown | [4.8](04-synchronization.md#48-synchronization-mechanisms), test R6-17 | V2 |
| 11 | Two Hub database files, batched writing of announcements, a limit on disk writes | [11.7](11-protocols-and-data.md#117-hub-data-model), [14.1](14-scaling.md#141-load-model) | V2 |
| 12 | One cipher for secrets, Argon2id with `p = 1`, a separate process for the phrase | [3.1](03-records-and-identity.md#31-cryptographic-primitives), [3.4](03-records-and-identity.md#34-profile-a-cold-root-mvp) | Before the file format is fixed |
| 13 | Timestamp 7 days with automatic signing, snapshot 90 days | [9.2](09-updates.md#92-trust-model-tuf), [9.3](09-updates.md#93-protection-against-attacks-on-updates), [9.14](09-updates.md#914-issuing-new-releases-without-the-official-infrastructure) | V4 |
| 14 | Two state records instead of replacing a file. Snapshot by means of the database | [9.10](09-updates.md#910-atomic-installation-and-recovery-after-a-failure), [9.11a](09-updates.md#911a-updating-the-updater-the-launch-program-and-emergency-recovery) | V4 |
| 15 | Update rules for Docker | [9.9](09-updates.md#99-separate-updating-of-components), [12.1](12-usability.md#121-installation) | V4 |
| 16 | Diversity of sources, a source in Russia, stalled downloads | [9.5](09-updates.md#95-distribution), [11.3](11-protocols-and-data.md#113-hub-api), gate V4 | V4 |
| 17 | Authenticode adds to trust but is not a condition of it | [9.5](09-updates.md#95-distribution), [12.1](12-usability.md#121-installation) | V4 |
| 18 | Loopback with a token as an equal transport, explicit pipe permissions | [7.5](07-adapters.md#75-local-adapter-api-on-the-server) | V3 |
| 19 | An event queue instead of a callback | [7.5](07-adapters.md#75-local-adapter-api-on-the-server), [7.6](07-adapters.md#76-sdk) | V5 |
| 20 | A node inside the game process removed from the MVP | [7.6](07-adapters.md#76-sdk), [12.1](12-usability.md#121-installation) | V5 |
| 21 | The player's key does not enter the game process | [2.4](02-architecture.md#24-system-diagram), [7.6](07-adapters.md#76-sdk) | V3 |
| 22 | What to do without TLS key export | [6.8](06-players.md#68-protection-against-replay-and-relaying-at-sign-in), question Q-11 | Before V3 begins |

**List C: after the MVP.**

| No. | Change | Where applied |
|---|---|---|
| 23 | Status of the MASQUE draft. NAT hole punching forbidden in Protected | [5.3](05-discovery-and-visibility.md#53-three-server-visibility-modes), [5.4](05-discovery-and-visibility.md#54-protected-mode) |
| 24 | 1000-byte limit for a record in the DHT | [5.2](05-discovery-and-visibility.md#52-initial-discovery) |
| 25 | `.deb` and `.rpm` packages are updated by the package manager | [9.9](09-updates.md#99-separate-updating-of-components), [12.1](12-usability.md#121-installation) |

**What revision 2.2 does differently from the recommendation, and why.**

1. **Field test K-5 is not a condition of the PoC.** The recommendation included it in the PoC. The project owner postponed testing from Russian networks. In the plan, K-5 remains mandatory before HTTP/3 is included in the MVP and before the set of update sources is confirmed ([15.0](15-roadmap.md#150-early-proof-of-concept)).
2. **Dropping the regular comparison of announcements was marked as conditional.** The recommendation itself made it depend on check K-6. Both halves of K-6 have been carried out, and the rule became final together with two rules without which the model found lost records ([4.8](04-synchronization.md#48-synchronization-mechanisms), [4.10](04-synchronization.md#410-recovery)).
3. **Library names have not been carried into the plan.** They stay in `tech/00`–`04`. The plan and the specification describe formats and behavior, and according to the recommendation itself the update client library must be replaceable.
4. **The PoC estimate has grown by one week**, to 5–7 weeks, because of the added checks. The length of P0 and the time to the MVP have not changed.

**Corrections after the cross-check of revision 2.2.** Made before the plan was handed over for work. No decisions changed.

| Where | What was corrected |
|---|---|
| [4.8](04-synchronization.md#48-synchronization-mechanisms), [4.4](04-synchronization.md#44-duplicates-and-sequence-conflicts), test R6-22, check K-6 | A header is skipped only if its hash is known or its `(gen, ts)` is strictly lower. Identity records are requested for any unknown hash. Both evidence records go into the log. The earlier wording hid the second signature |
| [3.2](03-records-and-identity.md#32-record-envelope), [3.1](03-records-and-identity.md#31-cryptographic-primitives) | Order of record processing: the envelope with the common fields is parsed before the signature is verified, the body afterwards |
| [9.10](09-updates.md#910-atomic-installation-and-recovery-after-a-failure) | If one state record is damaged, the new one is written over the damaged one. If both are damaged, `crust-recover` is needed |
| [15.0](15-roadmap.md#150-early-proof-of-concept), gate P0 | For K-6 and K-7 the condition is "performed, result applied", because a negative outcome is acceptable for them |
| [2.6](02-architecture.md#26-components-and-responsibilities), [7.6](07-adapters.md#76-sdk) | The player's key and the `crust_identity_*` calls are assigned to the launcher or the sign-in helper |
| [4.10](04-synchronization.md#410-recovery), [11.1](11-protocols-and-data.md#111-composition-of-the-normative-specification) | Comparison after a partition includes the header list. A row on unclean Hub shutdown has been added |
| [5.2](05-discovery-and-visibility.md#52-initial-discovery), Q-4 | The Hubs in the initial list are placed in different locations, including Russia |
| [11.7](11-protocols-and-data.md#117-hub-data-model), [11.9](11-protocols-and-data.md#119-client-data-model) | The `gen` generation has been added to the `records`, `hwm` and `changelog` tables, and the version fields to `changelog`. `t_max` and `log_id` have been moved to a state file outside the database, as [4.10](04-synchronization.md#410-recovery) requires. `mirror_objects` is assigned to the "Important" file |
| [3.7](03-records-and-identity.md#37-protection-against-rollback-after-restoring-from-a-backup), [1.5](01-goals.md#15-conflicting-requirements-and-how-they-are-resolved) | The wording and two section references have been corrected |
| [3.8](03-records-and-identity.md#38-identity-conflicts), [4.1](04-synchronization.md#41-notation), [4.4](04-synchronization.md#44-duplicates-and-sequence-conflicts), [4.8](04-synchronization.md#48-synchronization-mechanisms), [4.10](04-synchronization.md#410-recovery), [11.7](11-protocols-and-data.md#117-hub-data-model), tests R6-24 and R6-25 | Result of the extended model (the first half of K-6): postponed headers, a cursor reset on `recovering`, evidence of double signing visible even after a new version, a deterministic choice of the stored pair, its retention period. Three inconsistencies in wording have been removed |
| [3.2](03-records-and-identity.md#32-record-envelope), [4.4](04-synchronization.md#44-duplicates-and-sequence-conflicts), [4.8](04-synchronization.md#48-synchronization-mechanisms), [4.10](04-synchronization.md#410-recovery), [11.2](11-protocols-and-data.md#112-record-types), test R6-12 | Result of the partial replication model: the game is part of the replacement key, identity records are replicated in full, cursors are reset when the scope changes, only a stored record counts as a duplicate |
| 9.2, [9.8](09-updates.md#98-compatibility-check-before-installation), [9.5](09-updates.md#95-distribution), test R3-17 | Release attributes have been moved from the metadata to a release description file whose hash is signed by the role. This removes the contradiction between the metadata size limit and keeping 10 releases |

## 0.9 Decision on important updates

After revision 2.2, the project owner decided that MANDATORY and CRITICAL releases are installed on every node of the official implementation without asking its owner. REGULAR releases stay the choice of the owner. Applied in [9.1](09-updates.md#91-properties-that-must-always-hold), [9.6](09-updates.md#96-channels-thresholds-and-release-types) and [9.7](09-updates.md#97-operator-policy). Tests R3-12, R7-14.

| | |
|---|---|
| **Before** | The owner chose `auto`, `window` or `notify` for these two types at installation |
| **Reason** | A server with a known hole endangers its players, and an outdated one stops working with the others |
| **Price** | Whoever holds the threshold of signing keys can run a program on every such node ([T-34](13-threat-model.md#133-threats-added-in-the-second-revision)). Owners can no longer protect themselves by a setting |
| **What stays** | The threshold of 3 of 5, the checks before the installation, the return to the previous version, and that no node is ever stopped remotely |

**Name of the previous project.** By decision of the project owner, this document contains no names, file paths or commit numbers of the previous project. [Appendix D](appendix-d-migration.md) describes the migration of any existing catalog.

**What remains undecided.** The project owner has decided all the licenses ([19.2](19-governance.md#192-licensing), question Q-1 is closed). The team members who hold keys, and the thresholds (Q-9): thresholds of 3 of 5 require five different people, and for three people the honest option is 2 of 3 for all roles. The first game server and launcher to connect (Q-11). The country and legal entity for Windows code signing (Q-12). People and servers for K-5 (Q-13).

---

[Plan index](README.md) · Next: [1. Goals, principles and scope](01-goals.md)
