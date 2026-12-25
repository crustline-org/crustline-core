# Architecture plan, revision 2.2

This is the full architecture plan of Crustline: every design decision, the reasons for it, the tests that have to confirm it and the questions that are still open. For a shorter introduction, read the [architecture overview](../architecture.md) first.

| | |
|---|---|
| **Status** | Revision 2.2. It aligns the plan with the final technology choice. The project owner has approved its nine changes to formats and networking |
| **Date** | 2026-12-25 |
| **Implementation** | Not started when this revision was written |
| **Language** | Translated from the Russian original. If a passage looks wrong or unclear, check it against the original before relying on it |

> [!IMPORTANT]
> The plan contains no measurements of an implementation. Figures for performance, resources and schedule are targets or calculations. The only results obtained so far come from models of the synchronization rules, described in [4.8](04-synchronization.md#48-synchronization-mechanisms) and [4.9a](04-synchronization.md#49a-checking-the-properties-on-adversarial-histories).

## Confidence labels

| Label | Meaning |
|---|---|
| **[FACT]** | Confirmed by reading a repository or a published document. The source is given |
| **[DECISION]** | A design decision of the plan. Not implemented and not verified |
| **[ASSUMPTION]** | A supposition or a target value. No measurements exist |

## Contents

### Foundations

| Section | What it covers |
|---|---|
| [0. Revision summary](00-revision-summary.md) | What changed in each revision and why, and what cannot be solved technically |
| [1. Goals, principles and scope](01-goals.md) | What Crustline is for, its principles in verifiable form, conflicting requirements |
| [2. Architecture](02-architecture.md) | Topology, system diagram, node modes, components, protocol versions |

### Protocol

| Section | What it covers |
|---|---|
| [3. Records and node identity](03-records-and-identity.md) | Cryptography, the record envelope, ServerID, key recovery and conflicts |
| [4. Hub synchronization](04-synchronization.md) | The formal model, replacement rules, change log, convergence |
| [5. Discovery, visibility and NAT](05-discovery-and-visibility.md) | Finding the network, Public, Private and Protected modes, relays |
| [6. Player identity and bans](06-players.md) | Player keys, linked identifiers, accounts, bans, attesters |
| [7. Universal Multiplayer Adapter](07-adapters.md) | Integration levels L0 to L2, compatibility, local API, SDK |
| [8. Multi-Hub](08-multi-hub.md) | Working with several Hubs at once |
| [9. Update system](09-updates.md) | TUF roles, thresholds, release types, installation, rollback, recovery |
| [10. Reputation and moderation](10-reputation.md) | Trust lists and signed reports, planned for stage P8 |
| [11. Protocols and data model](11-protocols-and-data.md) | API methods, record types, storage |

### Product and delivery

| Section | What it covers |
|---|---|
| [12. Usability](12-usability.md) | Installation, first run, local panel, resource limits |
| [13. Threat model](13-threat-model.md) | Adversaries, threats T-1 to T-35, protection of outgoing connections |
| [14. Scaling and performance](14-scaling.md) | Load model and performance targets |
| [15. MVP, roadmap and gates](15-roadmap.md) | Proof of concept, slices V1 to V5, stages, pass criteria |
| [16. Testing](16-testing.md) | Main tests, mandatory scenarios, tests for each finding |
| [17. Rationale](17-rationale.md) | Why each technology and design was chosen, and what was rejected |
| [18. Open questions and risks](18-open-questions.md) | Undecided questions, remaining centralization, research tasks |
| [19. Governance and licensing](19-governance.md) | Who controls what, licenses, the right to fork |

### Appendices

| Appendix | What it covers |
|---|---|
| [A. What is confirmed](appendix-a-verification.md) | What was checked and what was not |
| [B. Sources](appendix-b-sources.md) | Standards and publications |
| [C. Glossary](appendix-c-glossary.md) | Terms used in the plan |
| [D. Migrating an existing Hub](appendix-d-migration.md) | How an existing central catalog could move to Crustline |
| [E. Changes between revisions](appendix-e-changes.md) | Differences from revisions 1, 2 and 2.1 |

## Files mentioned in the plan

The plan refers to earlier revisions (`ARCHITECTURE_PLAN*.md`) and technology studies (`tech/00` to `tech/04`). These are the team's working files, and they are not part of this repository. The [technology page](../technology.md) summarizes the choices made in the studies.

The models of the synchronization rules (`model/`) are being added to this repository in [pull request 9](https://github.com/crustline-org/crustline-core/pull/9).
