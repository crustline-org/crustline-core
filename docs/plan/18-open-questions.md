# 18. Open questions, residual centralization and risks

## 18.1 Open questions

| No. | Question | Who decides | When | What happens if it is not decided |
|---|---|---|---|---|
| Q-1 | Closed on 2026-12-25. The project owner has decided the licenses of all parts and the patent pledge ([19.2](19-governance.md#192-licensing)) | — | — | — |
| Q-2 | Merged with Q-9 in revision 2.1 | — | — | — |
| Q-3 | Values of the constants: Δ, TTLmax by record type, the change log horizon, size limits | The specification authors, from the results of property tests and measurements | P0, refined at P2 | The document gives initial values as assumptions |
| Q-4 | Who maintains the distribution's initial Hub list, how independent Hubs get into it before a community appears, and who places the Hubs of this list in different locations, including Russia ([5.2](05-discovery-and-visibility.md#52-initial-discovery)) | The team | P1 | The list consists only of the team's nodes, and test BT-1 fails for new clients without an invitation. If all Hubs of the list are in one place, a new client depends on one network |
| Q-5 | Which OpenID Connect provider the reference attester uses in tests | The team | P3 | A test provider of our own is used |
| Q-6 | The threshold of garbage in the presentation for adversarial simulations | The specification authors | P0 | Gate P7 has no numeric criterion |
| Q-7 | The candidate tunnel protocol for the relay | From the results of R-2 | Before P7 starts | P7 does not start |
| Q-8 | Whether to accept profile B and the advanced player profile, and in what form | From the results of audit R-1 | Before P6 starts | P6 does not start. The network works on profile A |
| Q-9 | The composition of the initial team with keys, the procedure for replacing a departed member, the final thresholds by channel and release type ([9.6](09-updates.md#96-channels-thresholds-and-release-types)). Thresholds of 3 of 5 require five different people: several keys held by one person keep the numbers but not the protection. For three people the option is 2 of 3 for root, stable and priority | The team | P0, key ceremony | The first signed artifact cannot be published |
| Q-10 | The validity period and maximum age of a long-term attester statement, the default grace period ([6.9](06-players.md#69-attesters)) | The specification authors | P0, refined at P3 | The initial values of the document are used |
| Q-11 | Which game server and which launcher are connected first, and which two real multiplayer servers are used for R9-8 | The project owner and the team | Before V3 starts | It is unknown whether L2 is available ([6.8](06-players.md#68-protection-against-replay-and-relaying-at-sign-in)). Compatibility with real engines remains unconfirmed |
| Q-12 | The team's country and legal entity for obtaining a Windows code signature | The project owner | Before the first public release for Windows | The signing method cannot be chosen. The node still works: the code signature is not a condition of trust ([9.5](09-updates.md#95-distribution)) |
| Q-13 | Who will provide connections from two home and two mobile operators in Russia and a server at a Russian hosting provider for K-5 | The project owner | Before HTTP/3 is enabled in the MVP and before gate V4 | The MVP ships without HTTP/3. The reachability of update sources from Russia remains an assumption |
| Q-14 | Whether key export from the game connection is available on the first chosen engine ([6.8](06-players.md#68-protection-against-replay-and-relaying-at-sign-in)) | The team, after the answer to Q-11 | Before V3 starts | L2 is claimed only for the reference test game |

## 18.2 Residual points of centralization

No row is on the mandatory path of an already running network.

| Point | What the dependency is | What happens on failure | How it is reduced |
|---|---|---|---|
| The initial Hub list in the distribution | A new client without an invitation learns about the network from the list | A new client without another channel does not find the network | Several independent operators in the list. Invitations. Builds with their own list |
| DNS seeds | The registrar and the zone operator | One of the discovery channels does not work | One of several channels. The answers are not a source of trust |
| The original team as the only publisher of official releases | New releases of the official implementation ([9.1a](09-updates.md#91a-five-separate-areas-of-control)). A decision of the second audit | There are no new official releases. Nodes work. Existing releases are distributed. Only independent continuations under a different root are possible | A signature threshold within the team. The keys are not tied to the infrastructure (scenario A). An operator may change the root. Independent implementations with their own channels. No node can be stopped remotely |
| The timestamp and snapshot keys | Freshness of the metadata | Standard updating stops after expiry. Offline installation remains ([9.12a](09-updates.md#912a-standard-update-and-emergency-offline-installation)) | Two keys each, held by two team members, off the servers. Rotation through root |
| Attesters | Sign-in with a statement | New statements by this attester are not issued | A server accepts several attesters. Sign-in by key does not depend on them |
| External sign-in providers behind an attester | A provider can block an account | The player loses one of the sign-in methods | Linking several identifiers to an IPID |
| Relay operators (P7) | Availability of a server in Protected mode | The server is unavailable if all of its relays fail | Several relays with different operators. The option to run one's own |
| Source code hosting | Convenience of development | The network is not affected | Repository mirrors. Reproducible builds |
| The specification authors | Development of the protocol | The network works on the current version | An open license, the right to fork, conformance as the definition of compatibility |
| Large Hubs | Convenience: most clients may use a few popular Hubs | Concealment of a server by a large Hub reduces its visibility | A client queries several Hubs. Any server can run a Full Node. This is social rather than protocol centralization, and the protocol does not eliminate it |

## 18.3 Risks

| Risk | Probability | Impact | Response |
|---|---|---|---|
| The time to MVP has grown several times relative to the first revision | High | First users come later | Vertical slices: the PoC gives the first working chain in 5–7 weeks, V1 gives a working system 14–18 weeks from the start. Every slice can be demonstrated |
| The identity audit does not give a positive conclusion on profile B | Medium | P6 is postponed | The network works on profile A. The limitations are written down |
| Independent Hub operators do not appear | Medium | De facto centralization on the team's nodes | A Full Node is enabled with one parameter. AT-1 requires outside owners. A P9 criterion |
| Updates turn out to be harder than estimated | Medium | Gate V4 and the MVP slip | Work starts at P1. Manual updating with signature verification is available from the first day |
| Node clocks diverge by more than Δ | Low | The node's records are rejected | The node compares its time with that of several Hubs and informs the operator. A Hub returns the reason for a refusal |
| The specification is not sufficient for an independent implementation | Medium | The code becomes the de facto standard | R10-3 at gate P0. The rule of [15.6](15-roadmap.md#156-what-counts-as-an-independent-implementation) on correcting the specification |
| The network is abused for attacks on third parties | Medium | Reputational and legal damage to Hub operators | Measures T-19…T-26. Check budgets. Tests R7-1, R7-3, R7-6 |
| Capture of the signer threshold | Low | A malicious release on every node of the official implementation ([0.9](00-revision-summary.md#09-decision-on-important-updates)) | For REGULAR releases: installation delay, staged rollout, rebuilders, manual mode. For the others: a threshold of 3 of 5, rebuilders. The remainder that cannot be eliminated is recorded in [0.5](00-revision-summary.md#05-what-cannot-be-solved-technically) |
| Catalog spam with cheap identities | High | Garbage in the presentation | Local admission at Hubs, reachability check, identity age, lists (P8). No solution is both free and open; this is recorded as a limitation |
| A small team | High | Schedule | The estimates are for four developers. With a smaller team the slices are done one after another and the time grows proportionally |
| The update client and HTTP/3 libraries are young and have not reached a stable version | Medium | Errors and incompatible changes | The update client is hidden behind an interface of our own and is replaceable. HTTP/3 is optional. A second verification of releases by another implementation |
| The team's experience with Rust is unknown | Medium | Schedule and quality | Check K-1 in the first two weeks. Fallback: Go |
| The networks of some players cut off large responses | Medium, according to other people's publications | The catalog and updates are unavailable to some players | Small pages, switching the path and the Hub when a response stalls, diversity of sources, downloading in chunks. Confirmed by K-5 |
| Nothing has been tried on real Windows, Docker and game engines | High | Surprises at the first installation | Checks K-7 in the PoC and [16.8](16-testing.md#168-technology-choice-checks-by-stage) by slice |
| The team is unavailable and a vulnerability is found in the official implementation | Low | A fix cannot be published as an official release | The 3 of 5 threshold for CRITICAL allows two members to be absent. An independent continuation under a different root ([9.14](09-updates.md#914-issuing-new-releases-without-the-official-infrastructure), scenario B). The remainder is recorded in [0.5](00-revision-summary.md#05-what-cannot-be-solved-technically) |
| The raised threshold slows down an urgent fix | Medium | Delay in publishing a CRITICAL release | The threshold value is an assumption and is reviewed in P0 (Q-9) |
| Owners enable Protected and consider themselves anonymous | Medium | A false sense of security | The mode's wizard shows the "who knows what" table ([5.4](05-discovery-and-visibility.md#54-protected-mode), item 9) and requires confirmation |
| The PoC drags on and becomes the basis of the MVP without review | Medium | Experimental code in the product | The limited composition of [15.0](15-roadmap.md#150-early-proof-of-concept). The rule on the status of the code. The PoC gate |

## 18.4 Research tasks

The result of each task is a written report. No task blocks the MVP, except for the stated parts of R-5 and R-6.

| No. | Task | Question | Needed by |
|---|---|---|---|
| R-1 | Identity with root rotation and the advanced player profile | Whether profile B conforms to the published KERI specification as far as pre-commitment is concerned. Whether an existing implementation can be used instead of one of our own. Whether there is an analyzed scheme that gives the properties of the candidates in [6.4](06-players.md#64-advanced-profile-p6-only-after-the-audit). The conclusion of an external cryptographer | Decision at gate P0, implementation at P6 |
| R-2 | Tunnel for the relay | Whether MASQUE CONNECT-UDP with binding and a WireGuard-based tunnel are suitable for UDP and TCP game traffic when the server makes the outgoing connection: overhead, maturity of implementations, passing the player's address to the node, protection against abuse | Before P7 |
| R-3 | A public DHT as a discovery channel | Availability, resistance to poisoning, legal and reputational consequences of using a shared DHT | Before P7 |
| R-4 | Set reconciliation | At what catalog size and divergence buckets stop being sufficient. A comparison with range-based reconciliation on the executable model | P2, from measurements |
| R-5 | Storing secrets on the platforms | What system stores and hardware modules on the target platforms offer for Ed25519 keys. Which of this is applicable at levels A and B | P3. Level C does not depend on the result |
| R-6 | Reproducible builds | Whether bit-for-bit reproducibility is achievable for all target platforms with the chosen toolchain. For Windows: which build method gives a match for two people. According to `tech/04-updates.md`, 6.2, a detached code signature does not interfere with reproducibility | Check K-7 in the PoC, P1 for Linux, V4 for the rest |

---

Previous: [17. Rationale for the decisions](17-rationale.md) · [Plan index](README.md) · Next: [19. Governance, licensing and the right to fork](19-governance.md)
