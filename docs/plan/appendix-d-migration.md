# Appendix D. A separate line of work: migrating an existing Hub

This appendix does not define the architecture of Crustline. It shows that an existing catalog can become one of the consumers of the protocol. No criterion of section [15](15-roadmap.md) depends on this work. If it is not done, the plan remains complete.

## D.1 Context

**[FACT]** from reading the repositories:

| No. | Observation |
|---|---|
| H1 | The existing Hub is a single script on one vendor's platform with a database from the same vendor |
| H2 | Players sign in through external accounts of two services. There is no independent player identity at the Hub level |
| H3 | Servers report themselves with periodic signals every 60 seconds |
| H4 | A client gets the server's address only in the Hub's response to a sign-in request |
| H5 | The sign-in ticket is signed with the Hub's key. The server trusts the Hub |
| H6 | An agent on the owner's machine polls the Hub and receives commands from it |
| H7 | The build manifest is signed with a single key located in the build system |
| H8 | A server update can be initiated from the Hub's side |
| H9 | Bans by device and address are kept at the Hub level and apply globally |

The appendix is applicable to any existing centralized catalog of game servers with similar properties. Observations H1–H9 describe one example that was studied and are given without its name.

## D.2 Mapping

| Existing | In Crustline | What changes for the owner |
|---|---|---|
| H1, a single Hub | A Hub is one of many untrusted caches | The server publishes to several Hubs |
| H2, sign-in through external services | The external services become attesters. Sign-in by key is added | The player keeps the previous sign-in method and gets an independent one |
| H3, signals | A signed announcement with a limited lifetime | The record is verified by any client |
| H4, the address only through the Hub | The address is in a signed announcement or in an invitation | Connecting without a Hub is possible |
| H5, a ticket from the Hub | Sign-in with the player's key directly to the server | The Hub takes no part in sign-in |
| H6, commands from the Hub | None. Only the owner controls the node | The Hub cannot control the server |
| H7, one signing key | A signature threshold according to TUF | One person cannot publish a release |
| H8, an update on the Hub's command | The operator's policy ([9.7](09-updates.md#97-operator-policy)) | An update only by the owner's decision |
| H9, global bans at the Hub | Bans at the server by IPID. Shared lists only by the server's choice | The Hub cannot bar a player from the whole network |

## D.3 Stages

Every stage is reversible. None starts before the corresponding gate of the core.

| Stage | Content | Requires |
|---|---|---|
| M0 | The decision of the existing catalog's owner to migrate | — |
| M1 | Existing servers get a Crustline identity and publish signed records in parallel with the previous signals | V1 |
| M2 | The existing Hub starts serving signed records through the Crustline API as one of the network's Hubs | V1 |
| M3 | Independent Hubs appear. The client queries several | V2 |
| M4 | The existing sign-in services are connected as attesters. Servers create links from the previous accounts to IPIDs | V3 |
| M5 | Moving the bans: the Hub's global bans are published as a list that servers subscribe to by their own choice. Local bans are moved to the servers' databases | V3. Shared lists in full form at P8 |
| M6 | Updates move to a repository with a signature threshold. The update command from the Hub's side is switched off | V4 |
| M7 | The command channel from the Hub to the agent is switched off | M6 |
| M8 | The existing Hub remains one of the equal Hubs or is retired | MVP gate |

An adapter for the existing engine is a separate package with its own publisher and its own release cycle ([1.3](01-goals.md#13-independence-of-the-architecture)). Its readiness is not a criterion of any gate of the core.

---

Previous: [Appendix C. Glossary](appendix-c-glossary.md) · [Plan index](README.md) · Next: [Appendix E. Changes relative to the first revision](appendix-e-changes.md)
