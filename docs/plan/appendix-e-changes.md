# Appendix E. Changes relative to the first revision

The first revision is kept unchanged in the file `ARCHITECTURE_PLAN.md`.

## E.1 Removed completely

The components excluded by finding 1 of the first audit are absent from the document and have no replacement, stub or postponed stage. The record type, reputation factor, stage, test scenario S-12, open question, research task and sources that depended on them were removed together with them. The list of terms for the automated check is kept in test R1-1, not in this document.

## E.2 Changed in substance

| Area | First revision | Second revision | Finding |
|---|---|---|---|
| MVP | Catalog and direct connection | Five slices: network, synchronization, player sign-in, updates, minimal SDK | 2 |
| Updates | A separate late stage | Design in P0, work from P1, full implementation in the MVP. Section [9](09-updates.md) | 3 |
| Identifier linking | A brief description | Model, operations, bans, limitations. Sections [6.5](06-players.md#65-identity-mapping-the-model)–[6.7](06-players.md#67-bans) | 4 |
| Root rotation | Required a signature by the previous key, which contradicted recovery after its loss | Profile A in the MVP. Profile B with a signature only by the pre-committed key, after an audit | 5 |
| Identity conflicts | The first record seen | The objective `disputed` state | 5, 6 |
| Record versions | A counter without a limit | The author's time with a future limit | 6 |
| Synchronization | A description of mechanisms | A formal model with convergence conditions. Section [4](04-synchronization.md) | 6 |
| Player identity | A key blinding scheme as the solution | A basic profile on standard primitives. The previous scheme is a candidate for audit | 5 |
| Threat Model | T-1…T-18 | T-19…T-35 added | 7 |
| Server address | Published by default | Public, Private, Protected. Nothing is published without the owner's choice | 8 |
| Compatibility | Comparison of labels | A descriptor of seven fields, three outcomes | 9 |
| Existing project | Present in the main text | Moved to [Appendix D](appendix-d-migration.md) | 10 |
| Independent implementations | A second implementation in another language | A definition of independence in [15.6](15-roadmap.md#156-what-counts-as-an-independent-implementation) | 10 |
| Roadmap | The previous order | The order according to finding 11, cross-cutting tracks | 11 |
| Tests | Twelve scenarios | Eleven scenarios, ten update scenarios, tests for the findings, IT-MAIN, BT-1, AT-1, assignment to stages | 12 |
| Time to MVP | 8–12 weeks after P0 | 31–42 weeks, including P0. In revision 2.1: 33–44 weeks | 2, 13 |

## E.3 Numbering

The numbering of sections has changed. The identifiers of threats T-1…T-18 and scenarios S-1…S-11 are kept. The identifiers of open questions and research tasks were renumbered.

## E.4 Changes of revision 2.1 relative to revision 2

Revision 2 is kept unchanged in the file `ARCHITECTURE_PLAN.rev2.md`. The table mapping changes to the findings of the second audit is in [0.6](00-revision-summary.md#06-revision-21-mapping-to-second-audit-findings).

| Area | Revision 2 | Revision 2.1 |
|---|---|---|
| The right to publish official releases | A group of signers from different organizations | Only the original team. Five separate areas of governance ([9.1a](09-updates.md#91a-five-separate-areas-of-control)) |
| Release types | A security fix attribute | REGULAR, MANDATORY, CRITICAL with signed attributes and a policy chosen at installation ([9.6](09-updates.md#96-channels-thresholds-and-release-types), [9.7](09-updates.md#97-operator-policy)) |
| Signature thresholds | Common to stable and lts | Separate by channel and type. A raised threshold for MANDATORY and CRITICAL |
| Releasing without infrastructure | A single "the developers disappeared" scenario | Scenario A (the team exists, the infrastructure does not) and scenario B (no team). Metadata distribution through `mirror/offer` |
| Expired metadata | A policy parameter allowed manual installation | The parameter was removed. A separate emergency offline installation ([9.12a](09-updates.md#912a-standard-update-and-emergency-offline-installation)) |
| Inception | Contained a random value and a time | Deterministic. The ServerID is recovered from the phrase without a Hub ([3.4a](03-records-and-identity.md#34a-serverid-recovery-what-exactly-is-needed)) |
| Delegation generation | A counter with a step of one | Issue time |
| Record version | `(ts, hash)`, `hwm` reset on a key change | `(generation, ts, hash)`, no reset |
| Proofs of previous generations | Only the number was kept | The slot's last delegation is kept, including a revocation and an expired one, for a limited time ([4.5](04-synchronization.md#45-identity-records)) |
| Synchronization change log | A cursor without a generation | `log_id`, a single rule for a reset cursor |
| Clock | System | Non-decreasing effective time, the `clock_suspect` state ([4.7a](04-synchronization.md#47a-protection-against-rollback-of-the-system-clock)) |
| Author rule A1 | Absent | Added from the result of the model |
| Checking the properties | Rationale in the text | Additionally, a run of the model on adversarial histories ([4.9a](04-synchronization.md#49a-checking-the-properties-on-adversarial-histories)) |
| Data migration | A copy while the node is running | A copy while the node is stopped, one record switches the version and the data, a change journal for the trial period, two rollback paths |
| Updater, launch program, emergency recovery | The launch program was considered immutable | [9.11a](09-updates.md#911a-updating-the-updater-the-launch-program-and-emergency-recovery) |
| Visibility modes | A table and a description | Formal rules, structures of the first version, a list of leak paths, TCP and UDP, a ban on combining with a Hub, a self-check, a ban on falling back to Public |
| Attester statement | One message with a one-time session value | A long-term statement and a separate session proof. A table of operation when the provider is unavailable |
| Attester identity | The key in the namespace name | `AttesterID`, kept when keys change |
| Invitation | An identifier namespace | Only an admission condition |
| Account merging | A list of steps | One transaction and an order of work with the game in which bans are not lost |
| L1 token | "Bound to the player's key" | A bearer token, the limitation is stated |
| Protection of outgoing connections | For the reachability check | A common mechanism for all components ([13.5](13-threat-model.md#135-common-protection-of-outgoing-connections)) |
| R3-9 | One test at V5, required by gate V4 | R3-9 at V4 and R3-10 at V5 |
| Scenario S-9 | "Different engines" | Checks the mechanism. Real engines: R9-8 |
| Plan | P0, then the slices | A PoC with ten experiments before the slices ([15.0](15-roadmap.md#150-early-proof-of-concept)) |
| Time to MVP | 31–42 weeks | 33–44 weeks |
| Protected mode at P7 | 10–14 weeks | 12–16 weeks |

## E.5 Changes of revision 2.2 relative to revision 2.1

Revision 2.1 is kept unchanged in the file `ARCHITECTURE_PLAN.rev2.1.md`. The table mapping the changes is in [0.8](00-revision-summary.md#08-revision-22-mapping-to-the-technology-choice-changes).

| Area | Revision 2.1 | Revision 2.2 |
|---|---|---|
| Ed25519 verification | A reference to RFC 8032 | A strict rule of five conditions |
| Encoding | Deterministic CBOR | A narrow profile checked by re-encoding |
| Record envelope | A signature over the record without the signature field | `[payload, sig]`, a Hub does not re-encode records |
| Record hash | Of the whole record | Of the content without the signature |
| ServerID | From the inception with the signature | From the content of the inception without the signature. HKDF from the entropy of the phrase |
| Transport | QUIC and HTTP/3, HTTP/2 as the fallback | HTTP/2 over TCP is mandatory, HTTP/3 is the second path |
| Synchronization change log | Served records | Serves headers, bodies are requested by hash |
| Comparison of announcements | By buckets, regularly | Only a header list after a cursor reset. Delivery by the log and the postponed headers |
| `log_id` | New on recovery | Also after an unclean shutdown |
| Hub database | One file | Two files, batched writing of announcements |
| Release type | By role | By the file path assigned to the role |
| Update metadata algorithms | Not specified | Ed25519 and P-256 |
| Timestamp and snapshot | 1 day and 7 days | 7 days with automatic signing, and 90 days |
| Version switchover | Atomic replacement of a file | Two state records with a number and a checksum |
| Update sources | Several sources | A diversity rule, including a source in Russia. Stalled download |
| Docker | An image | An image with one version, updated by changing the image |
| Local API | Loopback as the fallback | Three equal transports with rules |
| SDK | A callback, the node in the game process, keys in the SDK | An event queue, the node only as a separate process, the player's key outside the game |
| L2 | For any engine with the SDK | Only where channel binding is confirmed |
| Cipher for secrets | Two options | One |
| PoC | E1–E10, 4–6 weeks | Checks K-1…K-4, K-5a, K-6…K-8 added, 5–7 weeks. K-5 moved out |
| Language | A decision of the plan | Decided by the project owner: Rust |

## E.6 After revision 2.2

| Area | Revision 2.2 | Now |
|---|---|---|
| MANDATORY and CRITICAL releases | The owner chooses `auto`, `window` or `notify` | Installed without asking the owner, within 7 days and 24 hours ([0.9](00-revision-summary.md#09-decision-on-important-updates)) |
| Modes `auto-security` and `off` | Part of the policy | Removed, because important releases are always installed |

---

Previous: [Appendix D. A separate line of work: migrating an existing Hub](appendix-d-migration.md) · [Plan index](README.md)
