# 15. MVP, roadmap, dependencies and gates

## 15.0 Early Proof of Concept

**[DECISION of revision 2.1]** A small vertical experiment is carried out before the full-scale MVP. Its purpose is to check the fundamental decisions as early and as cheaply as possible, with real processes on a real network. An error in the foundation found in the sixth week costs incomparably less than one found at MVP acceptance.

**Place in the plan.** The PoC starts in the first week and runs in parallel with P0. The PoC report is a condition of gate P0. **[ASSUMPTION]**: two developers, 5–7 weeks. The estimate in revision 2.1 was 4–6 weeks; a week was added for the technology choice checks (below). The duration of P0 does not change.

**The PoC is built directly on the format of revision 2.2:** the `[payload, sig]` envelope, the narrow CBOR profile, strict Ed25519 verification, ServerID from the content without the signature, HTTP/2 as the mandatory transport, a change log with headers, role paths in the update metadata. These nine rules were approved before the start of the PoC precisely because fixing them later would break compatibility.

**Status of the code.** The PoC code is experimental. It is carried over to the MVP only after ordinary review and only where it conforms to the specification. The source of truth remains the specification, not the PoC code.

**Composition.**

| Component | What is included | What is deliberately simplified or excluded |
|---|---|---|
| Hub, two instances | Admission and verification of records, catalog, identity records, a change log with `log_id` that serves headers, requesting records by hash, a header list after `cursor_reset`, serving of update files and metadata, acceptance of `mirror/offer`. HTTP/2 transport. An experimental build with HTTP/3 behind a flag | No digest comparison, address exchange, partial scope, admission policy or reachability check |
| Game server node, one | Profile A identity with a deterministic inception, a working key, an announcement, an endpoint with proof of key, player sign-in by key, a built-in test room with a participant list | No adapters or levels L0 and L1, attesters, Identity Mapping beyond a "key and account" table, bans, or Private and Protected modes |
| Command-line client | Catalog from two Hubs, merging, verification of signatures and identity, sign-in, a saved server | No interface, no compatibility check beyond the game identifier |
| Updates | TUF metadata with the root and targets roles at a threshold of 2 of 3, snapshot, timestamp, role paths according to [9.2](09-updates.md#92-trust-model-tuf). A release tool on a separate code base. Updater: download from a Hub, verification, installation by replacing the version on command | TUF client: an existing library behind a narrow interface, not an implementation of our own. No channels, policy, staged rollout, data migration, state journal or rollback |
| Record verifier | A separate program by the second developer in TypeScript, written only from the draft specification. Signatures are verified through libsodium | Only verification of records and identity |

Not included: Full Node, SDK, relay, reputation, panel, installer, conformance tests in full form.

**Experiments and criteria.** Each is carried out on two Hubs run by two different people on different machines on the internet, not on one computer.

| No. | Experiment | Success criterion | Which decision it checks |
|---|---|---|---|
| E1 | Two independent Hubs: different operators, machines and identities, no shared configuration | Both accept the server's records and serve the catalog | A Hub as an untrusted cache ([2.3](02-architecture.md#23-decision)) |
| E2 | One game server publishes to both Hubs | The client gets the record from either of them and verifies it without trusting the Hub. A record modified at a Hub is rejected by the client and by the second verifier | Self-certifying records ([3.2](03-records-and-identity.md#32-record-envelope)) |
| E3 | A player connects | Sign-in by key succeeds. A replay of an intercepted sign-in is rejected | Sign-in without a provider ([6.2](06-players.md#62-basic-player-key-profile-mvp), [6.8](06-players.md#68-protection-against-replay-and-relaying-at-sign-in)) |
| E4 | Permanent ServerID | The ServerID is the same after a restart, after a change of the working key and after installation on a new machine from the phrase alone with the Hubs switched off | Deterministic recovery ([3.4a](03-records-and-identity.md#34a-serverid-recovery-what-exactly-is-needed)) |
| E5 | The server's IP address changes | A client that has the server saved finds it by ServerID through a Hub and connects. The time to connection is measured and recorded | Identity does not depend on the address ([3.9](03-records-and-identity.md#39-binding-the-transport-to-the-identity)) |
| E6 | Catalog synchronization | A server publishes only to Hub A and appears in Hub B. After Hub B is restored from an old copy, `log_id` changes and Hub A gets the current state | Pull synchronization, `log_id` ([4.8](04-synchronization.md#48-synchronization-mechanisms)) |
| E7 | Publishing a signed update | A release with two signatures of three is accepted. A release with one signature is rejected | Signature threshold ([9.2](09-updates.md#92-trust-model-tuf)) |
| E8 | Getting an update from an independent Hub | The set is passed to Hub B with a `mirror/offer` request. The node installs a release obtained only from Hub B. A file with a changed byte is rejected | Distribution without transferring authority ([9.5a](09-updates.md#95a-distributing-fresh-metadata-without-transferring-authority)) |
| E9 | Shutdown of the original infrastructure | Hub A, the source update server and the domain name are declared "official" and switched off | Independence from the original infrastructure ([1.1](01-goals.md#11-goal)) |
| E10 | The network keeps working | After E9, for at least 24 hours: the catalog through Hub B, sign-in, direct connection to a saved address, installation of a release published after the shutdown (scenario A), publication of a second, new server through Hub B | The same |

**Technology choice checks.** Added in revision 2.2 from `tech/00-recommendation.md`, section 5.1. The PoC includes only those that can overturn a technology choice or the format. The thresholds are **[ASSUMPTIONS]**.

| No. | Check | Criterion | What it decides | Relation to the experiments |
|---|---|---|---|---|
| K-1 | The first two weeks: record admission and verification, SQLite and HTTP in Rust, done by the future authors | Done on their own, and the authors are ready to maintain the code | Whether Rust stays. Fallback: Go | Before E1 |
| K-2 | The reference implementation and the second verifier check the same records: Ed25519 vectors, including all small-order points, a random stream of CBOR bytes, ServerID recovery from the phrase | Not a single discrepancy | The strict signature rule, the CBOR profile, the envelope, the ServerID derivation | E2, E4 |
| K-3 | A record with an unknown field and one of an unknown type pass through a Hub of the previous version | The bytes are unchanged and the signature is valid | The `[payload, sig]` envelope | E2 |
| K-4 | Clients in two languages check the node's key from the certificate. An intermediary substitutes the certificate | The implementations are compatible, the substitution is rejected | Sign-in without a certificate authority ([3.9](03-records-and-identity.md#39-binding-the-transport-to-the-identity)) | E3 |
| K-5a | On a test bench: UDP is closed, TCP is closed, the response stalls after 16 KB | The client switched the path or the Hub by itself, the first list was obtained within 5 s | The client rules in [11.3](11-protocols-and-data.md#113-hub-api) | E1, E2 |
| K-6 | Synchronization of 10,000 records in two ways: with regular comparison of announcements and without it. Before that, the model of [4.9a](04-synchronization.md#49a-checking-the-properties-on-adversarial-histories) is extended with a change log with headers and cursors, including the rule for skipping headers and the propagation of both records of `equivocated` and `disputed` pairs, and is run without comparison of announcements | The catalogs converged after a break, the properties of [4.9](04-synchronization.md#49-convergence-and-acceptable-divergence) hold, traffic and delay are measured | Whether dropping the regular comparison of announcements ([4.8](04-synchronization.md#48-synchronization-mechanisms)) becomes final | E6 |
| K-7 | Two people on two machines build the node with SQLite for Linux and for Windows. The result is run on real Windows 10 and Windows Server 2019 | The hashes match, the program works | The build method for Windows, task R-6 | E7 |
| K-8 | TUF client: threshold cases and the official conformance test suite. Then a release by two people with hardware keys while the code hosting is switched off | Everything passed, the node accepted the release from Hub B alone | The choice of TUF library, role paths, P-256 | E7, E8 |

**Order.** K-1, K-2 and the model extension from K-6 are done first. If K-1 or K-2 fails, the rest does not start.

**The K-5 network field test has been taken out of the conditions of the first prototype.** This is a decision of the project owner: testing from Russian networks is done later. The test requires people with connections from two home and two mobile operators in Russia and in three more countries, as well as servers at one Russian and two foreign hosting providers.

| | |
|---|---|
| What K-5 checks | HTTP/2 and HTTP/3, responses of 10, 50 and 300 KB and a release-sized file, from each network to each hosting provider |
| Criterion | Every operator got everything from at least one source. HTTP/3 is considered useful if it completed a noticeable share of the attempts in which HTTP/2 could not and worked without failures. **[ASSUMPTION]**: a threshold of 3% |
| What it does **not** affect | The PoC gate and the start of slices V1–V3 |
| What it must precede | Enabling HTTP/3 in the MVP build. Until K-5, HTTP/3 stays behind a build flag and the MVP ships with a single mandatory path, HTTP/2 |
| What else it precedes | Gate V4 as far as the initial list of update sources is concerned ([9.5](09-updates.md#95-distribution)): without K-5 the requirement "a source reachable from Russia" remains an assumption |
| If K-5 has not been done by the MVP gate | The MVP ships without HTTP/3. This is recorded as a known limitation, not as a gate failure |

K-5 can be started at any time: it needs test files and a simple server, not a finished Hub. Check K-5a is done on a test bench and stays in the PoC.

**What is measured.** Record sizes, verification time, propagation time between Hubs, time to connection after an address change, clock divergence between the participants' machines. These are the first real measurements of the project. Until they are obtained, all numbers in the document remain assumptions.

**PoC gate.**

| Outcome | Action |
|---|---|
| Experiments E1–E10 and checks K-1…K-4, K-5a and K-8 passed. Checks K-6 and K-7 were carried out and their result was applied according to the rows below | The report is attached to gate P0 |
| Check K-1 failed | The language decision is revisited before continuing |
| Check K-6 | **Carried out with a positive result** ([4.8](04-synchronization.md#48-synchronization-mechanisms)). Regular comparison of announcements is not used; step 6 and the rule on cursors in [4.10](04-synchronization.md#410-recovery) are mandatory. Repeating the measurement on several machines is part of the MVP gate, "Convergence on real processes" |
| Check K-7 for Windows was carried out with a negative result | An acceptable outcome. The fallback build method from `tech/00-recommendation.md`, 2.1, is used. The signature threshold for the Windows build is considered unconfirmed until the check is repeated. For Linux, K-7 must pass |
| An experiment failed because of an error in the PoC code | Fix and repeat |
| An experiment failed because of a design decision | The corresponding section of the plan is revised before P0 is closed. The MVP is not started on the basis of an unverified decision |
| The second verifier could not implement verification from the draft specification | The specification is corrected before P0 is closed |

**What the PoC does not prove.** Scale, resilience to malicious participants, safety of updates under failures, suitability for real engines. These are tasks of the MVP slices and the later stages.

## 15.1 What the MVP must prove

The claim: **several independent game server owners keep the whole network running without the infrastructure of the original developers.** "The whole network" means four functions: the catalog, player sign-in, connecting, and distribution and installation of updates.

The MVP of the first revision proved only the first and the third. In the second revision the MVP consists of five vertical slices. Each slice is a working system with its own gate.

| Slice | Stage | What works after the slice | What it adds to the proof |
|---|---|---|---|
| **V1** | P1 | Game Server and Dedicated Hub. Signed records. Publishing to several Hubs. Catalog. Direct connection, invitations. Public and Private modes | A catalog and connections without a single mandatory node |
| **V2** | P2 | Full Node. Synchronization between independent Hubs. Address exchange. Partial replication. Recovery | The catalog is maintained by the server owners themselves |
| **V3** | P3 | Basic player identity. L1 and L2 sign-in. Internal accounts and bans. OpenID Connect attester | Player sign-in without a central provider |
| **V4** | P4 | The complete update system of section [9](09-updates.md). Mirrors on Hubs | Updates without the developers' server |
| **V5** | P5, first part | Minimal SDK, C binding, reference test game at three levels, compatibility check | The network is suitable for different engines |

**What is not in the MVP and why.**

| Not included | Reason |
|---|---|
| Protected mode and relay | An optional component with a high cost. The record format supports it. P7 |
| NAT hole punching, discovery channels through the DHT and the local network | Not needed for the proof. P7 |
| Profile B and the advanced player profile | They require an audit. Finding 5 explicitly allows a simplified variant. P6 |
| Reputation, lists, moderation | Not needed for the proof. The record formats are reserved. P8 |
| A full independent Hub implementation | [0.4](00-revision-summary.md#04-where-the-audit-was-accepted-with-clarifications), item 3. P9 |
| SDK bindings other than C, distribution packages | P5, second part |

## 15.2 Cross-cutting tracks that run from the very beginning

Updates, identity and security are not added after the network. They run in parallel from the first day.

| Track | P0 | P1 | P2 | P3 | P4 | P5 |
|---|---|---|---|---|---|---|
| **Updates** | Design, TUF profile, key ceremony, first repository | Every build is signed by the threshold. Manual installation with verification. Development of the updater | Mirroring on Hubs | Account database migrations according to rule [9.11](09-updates.md#911-migration-of-local-databases-rollback-and-preservation-of-new-records) | Integration and gate V4 | Adapter updates |
| **Identity** | Formal model, audit, vectors | Node identity, profile A | Convergence of identity records, conflicts | Players, Identity Mapping | Repository identity | The `engine:` namespace |
| **Security** | Threat Model, test plan | Parser fuzzing, limits, reachability check with SSRF protection | Resilience of synchronization to a malicious neighbor | Tokens, local API | Supply chain, installer | Adapter isolation |
| **Conformance** | Vectors, test runner | CRUST-1, 2, 4, 10 | CRUST-3 | CRUST-5, 6 | CRUST-8 | CRUST-7, 9 |

Consequence for P4: work on the updater starts at the same time as P1, not after P3. The stage number reflects the order of the gates, not the start of the work.

## 15.3 Stages

The estimates are **[ASSUMPTIONS]** for a team of four developers and were recalculated relative to the first revision. They are given to compare stages and plan dependencies, not as a commitment.

| Stage | Content | Estimate |
|---|---|---|
| **PoC** Early vertical experiment | [15.0](#150-early-proof-of-concept). Runs in parallel with P0 | 5–7 weeks, within the duration of P0 |
| **P0** Specification and security audit | Documents CRUST-1…10, test vectors, conformance runner, design of the update system, key ceremony, formal models of sections [3](03-records-and-identity.md) and [4](04-synchronization.md), Threat Model, external audit, research tasks | 8–10 weeks. Two weeks more than in revision 2: part of the team is busy with the PoC |
| **P1** Minimal decentralized network (V1) | [15.1](#151-what-the-mvp-must-prove) | 6–8 weeks |
| **P2** Full Node, Dedicated Hub and Game Server in full composition (V2) | [15.1](#151-what-the-mvp-must-prove) | 5–7 weeks |
| **P3** Basic independent player authorization (V3) | [15.1](#151-what-the-mvp-must-prove) | 7–9 weeks |
| **P4** Secure distribution and installation of updates (V4) | All of section [9](09-updates.md). The work runs in parallel with P1–P3 | 10–12 weeks of work, finishing together with P3 |
| **P5** Universal Multiplayer Adapter SDK | First part (V5): the minimal SDK. Second part after the MVP: bindings, packages, query modules, documentation for adapter authors | 4–6 weeks and 6–8 weeks |
| **MVP acceptance** | Main integration test, full shutdown test, acceptance run on a real network | 3–4 weeks |
| **P6** Advanced identity and recovery | Profile B, advanced player profile. Only after the audit | 8–10 weeks |
| **P7** Scaling, NAT traversal and relay | Full implementation of Protected mode according to [5.4](05-discovery-and-visibility.md#54-protected-mode), NAT hole punching, discovery channels 7 and 8, 100,000 servers | 12–16 weeks. More than in revision 2: TCP, leak protection and the self-check were added |
| **P8** Reputation, trust lists and moderation | Section [10](10-reputation.md) | 6–8 weeks |
| **P9** Independent implementations and ecosystem development | A full independent Hub implementation, an independent launcher, handover of governance to an open protocol process (the keys of official updates are not handed over, [9.1a](09-updates.md#91a-five-separate-areas-of-control)), a drill on the live network | Ongoing |

**Time to MVP.** With P0 (including the PoC), P1, P2, P3, the first part of P5 and acceptance done in sequence, and P4 in parallel: from 33 to 44 weeks. The estimate in revision 2 was 31–42 weeks; the difference is due to the PoC. In the first revision the MVP was estimated at 8–12 weeks after P0, but it did not include players, updates, synchronization and the SDK.

After the MVP, P6, P7 and P8 are independent of each other and can run in parallel.

## 15.4 Dependencies

```text
 PoC ─> gate PoC ─┐
                  v
 P0 ──┬──> P1 (V1) ──┬──> P2 (V2) ──────────────┐
      │              │                           │
      │              └──> P3 (V3) ──> P5.1 (V5) ─┤
      │                                          ├──> MVP acceptance ─┬──> P6
      └──> P4 (V4) ──────────────────────────────┘                    ├──> P7
            (work starts with P1; gate V4 needs P2)                   ├──> P8
                                                                      └──> P5.2 ──> P9
```

| Stage | Requires | Reason |
|---|---|---|
| P0, gate | PoC | The PoC report is a condition of gate P0 |
| P1 | P0 | Specification, vectors, signed build |
| P2 | P1 | The records of V1 are what gets synchronized |
| P3 | P1 | Sign-in goes to the node's endpoint. It does not depend on P2 and can run in parallel |
| P4, gate | P0 to start, P2 for the gate | Mirroring between Hubs uses synchronization |
| P5.1 | P3 | The SDK wraps sign-in |
| MVP acceptance | P2, P3, P4, P5.1 | All four functions of the network |
| P6 | The MVP and a positive audit conclusion | Finding 5 |
| P7 | MVP | The relay uses the announcement format and sign-in |
| P8 | MVP | Player reviews use the attesters from V3 |
| P9 | MVP. The drill on the live network requires P7 | An independent implementation needs a stable specification |

## 15.5 GO/NO-GO gates

A stage is passed only if all criteria are met. The test identifiers are defined in section [16](16-testing.md).

**Gate P0**

| Criterion | Measurement |
|---|---|
| The specification is sufficient for implementation | A developer who did not take part in writing it and has not read the reference code implements verification of records and identity from the documents alone and passes 100% of the vectors (R10-3) |
| Early Proof of Concept | Experiments E1–E10 and checks K-1…K-4, K-5a and K-8 passed. Checks K-6 and K-7 were carried out and their result was applied to the plan ([15.0](#150-early-proof-of-concept), PoC gate). A report with measurements is attached. The K-5 field test is not a condition of this gate |
| Formal models | The executable model of sections [3](03-records-and-identity.md) and [4](04-synchronization.md) is extended relative to [4.9a](04-synchronization.md#49a-checking-the-properties-on-adversarial-histories). The log with cursors and partial scope have already been modeled ([4.8](04-synchronization.md#48-synchronization-mechanisms)). Digest buckets, several slots and profile B remain. The model is repeated independently of the authors: at least 100,000 adversarial histories without violating the properties of [4.9](04-synchronization.md#49-convergence-and-acceptable-divergence) and [4.9a](04-synchronization.md#49a-checking-the-properties-on-adversarial-histories) |
| External audit | At least two independent reviewers. Zero open findings of critical level |
| Audit of the identity rules | A written conclusion on profile A. A conclusion on profile B and on the candidates of [6.4](06-players.md#64-advanced-profile-p6-only-after-the-audit), or a decision to postpone |
| The update system is designed | CRUST-8 is ready. The key ceremony has been held and documented. The thresholds match [9.6](09-updates.md#96-channels-thresholds-and-release-types). The release type policy and the composition of the team with keys are written down |
| First signed artifact | The conformance runner is published through the update repository with a threshold signature |
| Research tasks | For each task in [18.4](18-open-questions.md#184-research-tasks) there is a report or a decision to postpone that names the stage |
| No excluded components | R1-1 |
| License | Decided by the project owner for all parts ([19.2](19-governance.md#192-licensing)). The texts of the licenses and of the patent pledge are in the repository |

**Gate V1 (P1)**

| Criterion | Measurement |
|---|---|
| Scenarios | S-2 (client part), S-3 (without authentication), S-4 (variants a and b), S-5 (client part), S-6, S-8: 100 runs each without failures |
| Node identity | R5-1…R5-9, R5-11, R5-12, R6-23 |
| Visibility modes | R8-1…R8-4, R8-8 |
| Resilience | R7-1, R7-3, R7-4, R7-5, R7-6, R7-7, R7-16 for the V1 components. Parser fuzzing for at least 24 hours of processor time without crashes |
| Conformance | CRUST-1, 2, 4, 10: 100% |
| No mandatory node | R10-5 |
| Builds are signed | Every build of the stage is published through the repository with the threshold |

**Gate V2 (P2)**

| Criterion | Measurement |
|---|---|
| Synchronization | R6-1…R6-22, R6-24, R6-25, R7-16 for synchronization |
| Identity conflicts | R5-10 |
| Scenarios | S-2 in full, S-5 in full, S-10 as far as unknown record types are concerned |
| Convergence on real processes | Three Hubs of three notional operators on different machines. After a partition of 1 minute to 24 hours, the catalogs of Hubs with the same policy match no later than after two reconciliation periods |
| Full Node | A network of Full Nodes only, without a single Dedicated Hub, passes the V1 scenarios |
| Conformance | CRUST-3: 100% |

**Gate V3 (P3)**

| Criterion | Measurement |
|---|---|
| Scenarios | S-3 with authentication, S-7 |
| Identity Mapping and bans | R4-1…R4-13 |
| Sign-in | Sign-in replay, relaying to another server, ServerID substitution: all rejected. R7-9, R7-10, R7-11, R7-16 for the attester |
| Two sign-in methods | Key-only sign-in and sign-in with a statement from an OpenID Connect attester on one server. Sign-in by key works with the attester switched off |
| Operation without hardware protection | All tests pass at level C of section [6.2](06-players.md#62-basic-player-key-profile-mvp) |
| Unlinkability | Two cooperating servers get the sign-in materials of one client. No transmitted field matches, and none can be derived from another. Checked against the field list of the specification |
| Conformance | CRUST-5, 6: 100% |

**Gate V4 (P4)**

| Criterion | Measurement |
|---|---|
| Update scenarios | U-1…U-12 |
| Update sources | The initial list follows the diversity rule of [9.5](09-updates.md#95-distribution). The reachability of a source from Russian networks is confirmed by the K-5 field test or recorded as an unconfirmed assumption with a plan for checking it |
| Additional checks | R3-1…R3-9, R3-11…R3-17, R7-16 for mirrors |
| Scenarios | S-10 in full, S-11 |
| Threats | R7-12, R7-13, R7-14 |
| Reproducibility | Two independent builders get the same hashes for all files of the release |
| No remote kill switch | Code review and a test: with unavailable sources and expired metadata the node works (U-8, U-9) |
| Migrations | The check of [9.11](09-updates.md#911-migration-of-local-databases-rollback-and-preservation-of-new-records) is enabled in CI and passes for every release of the stage |
| Conformance | CRUST-8: 100% |

**Gate V5 (P5, first part)**

| Criterion | Measurement |
|---|---|
| Scenario | S-9 |
| Compatibility | R9-1…R9-7 |
| Adapter and SDK updates | R3-10 |
| Independence from engines | R10-1, R10-2 |
| Adapters | R7-8 |
| Minimal SDK | The reference test game works at L0, L1 and L2 through the public API without using internal interfaces |
| What this gate does not confirm | Compatibility with real multiplayer engines. Three adapters of one test game check the mechanism, not engines. Confirmation on real engines is criterion R9-8 after the MVP |
| Conformance | CRUST-7, 9: 100% |

**MVP gate**

| Criterion | Measurement |
|---|---|
| All previous gates are passed | — |
| Main integration test | [16.2](16-testing.md#162-main-integration-test), 50 runs without failures |
| Full shutdown test | [16.3](16-testing.md#163-full-shutdown-test-of-the-official-infrastructure) |
| Acceptance run on a real network | [16.4](16-testing.md#164-acceptance-run-on-a-real-network) |
| Scenario | S-1 |
| Performance targets | Those marked in [14.3](14-scaling.md#143-performance-targets), measured |
| Resources | Within the table in [12.4](12-usability.md#124-minimum-resource-requirements), measured |
| Usability | Three people from outside the team connect a test server from the documentation in less than 15 minutes each |
| Transport | The mandatory HTTP/2 path passes all tests. HTTP/3 is in the MVP build only if the K-5 field test has been carried out and passed. Otherwise the MVP ships without HTTP/3, and this is recorded as a known limitation |
| Technology choice checks | All checks of [16.8](16-testing.md#168-technology-choice-checks-by-stage) assigned to slices V1–V5 are done |
| Independent verifier | R10-3 on the full set of records of the main test |
| Fork | R10-4 |
| Consistency of the documents | R13-1 |

**Gate P6**

| Criterion | Measurement |
|---|---|
| Audit | A positive written conclusion on the chosen schemes. Without it, NO-GO without exceptions |
| Profile B | Rows L12, L13 and L15 of the table in [3.6](03-records-and-identity.md#36-formal-description-of-the-life-cycle) pass as tests. The ServerID is preserved |
| Advanced player profile | Whoever holds a secret stolen from a device cannot take over the account. The holder of the cold secret gets the account back |
| Compatibility | Nodes of the MVP version keep working with profile A identities |

**Gate P7**

| Criterion | Measurement |
|---|---|
| Protected mode | R8-5…R8-7, R8-9…R8-15, R7-16 for the relay |
| Scenario | S-4, variants c and d |
| NAT | A matrix of NAT types with the measured share of successful connections for each method is published, including a server behind CGNAT through a relay |
| Scale | 100,000 simulated servers. The targets of [14.3](14-scaling.md#143-performance-targets) are met. The result is confirmed on real Hubs with at least 1,000 real nodes |
| Adversarial simulations | With a given share of malicious publishers, the share of garbage presented by the reference Hub is below the threshold set in P0 |

**Gate P8**

| Criterion | Measurement |
|---|---|
| Inflation | 10,000 statements from keys outside the trust set do not change the score |
| False complaints | 1,000 complaints from keys outside the trust set do not hide a server |
| One operator does not block | A server excluded by one Hub and one list remains discoverable and available |
| Transparency | The client shows the contribution of each factor |

**Gate P9**

| Criterion | Measurement |
|---|---|
| Independent Hub implementation | Satisfies the definition in [15.6](#156-what-counts-as-an-independent-implementation), passes 100% of conformance, synchronizes with the reference one in both directions |
| Independent launcher | Built by another team only on the public SDK or API |
| Real engines | R9-8 |
| Independent operators | At least three Hubs run by operators not connected with the authors |
| Drill on the live network | The authors' entire infrastructure is switched off for 72 hours. The network works |
| Change process | At least one protocol change proposal from an outside contributor has been accepted. Governance of the protocol has been handed over without handing over the keys of official updates |

## 15.6 What counts as an independent implementation

Two implementations in different languages do not by themselves prove independence: they can share an author, misunderstandings and a common library.

**[DECISION]** An implementation is considered independent if all of these conditions are met:

1. It is written from the normative specification. The authors do not use the reference source code as a source.
2. It shares no code with the reference implementation: no common internal library and no common module for encoding, signature verification or record rules. Only third-party general-purpose libraries are allowed, preferably different ones.
3. It passes the conformance tests as a black box over the network.
4. The test vectors have been checked by a third party: the set of vectors is not generated by the reference implementation alone. Every vector is reproduced by the minimal verifier from condition 1.
5. It interoperates with the reference implementation in both directions in the integration test.

**By stage.**

| Stage | What is required |
|---|---|
| P0 | An independent minimal verifier of records and identity. Conditions 1, 2, 4 |
| MVP | The same verifier confirms all records of the main test. A separate minimal command-line client built only on the public API |
| P9 | A full independent Hub implementation. All five conditions |

If a discrepancy between implementations is found, the specification is corrected, rather than one implementation being adjusted to the other.

---

Previous: [14. Scaling and performance](14-scaling.md) · [Plan index](README.md) · Next: [16. Testing](16-testing.md)
