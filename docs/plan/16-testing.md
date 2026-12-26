# 16. Testing

## 16.1 Levels and their roles

| Level | What it checks | What it is not |
|---|---|---|
| Test vectors | Encoding, signatures, identity, key derivation | — |
| Property tests and an executable model | The rules of sections [3](03-records-and-identity.md) and [4](04-synchronization.md) on random histories | A check of the implementation on a network |
| Fuzzing | Parsers, API handlers | — |
| Conformance | An implementation as a black box over the network | — |
| **Integration tests with real components** | Real processes, real sockets, real files on disk. Mandatory for every gate | — |
| Fault injection | Killing the process and simulating a power loss at every step of an update and of a database write | — |
| Deterministic network simulation | Scale, adversarial scenarios with thousands of nodes | **A replacement for integration tests.** It is used only for scale and for rare interleavings of events |
| Acceptance run on a real network | Operation over the internet between different providers | — |

**Rule.** A gate criterion stated as a scenario counts as met only on the result of an integration test with real components. Simulation is allowed as a criterion only where that is stated explicitly: the 100,000-server scale and the adversarial simulations of stage P7.

## 16.2 Main integration test

Identifier: **IT-MAIN**. It is run at the MVP gate and then for every release.

**Test bench composition.**

| Component | Number | Requirement |
|---|---|---|
| Game servers | At least 4 | The reference test game at L2, the same game at L1, a server at L0 with a query module, one server in Private mode |
| Hubs | At least 3 | Two Dedicated Hubs and one Full Node. Each has its own identity, its own configuration and its own admission policy. One has a partial scope |
| Clients | At least 4 | Different sets of Hubs in the address book. One is a minimal client on the public API |
| Authorization methods | At least 2 | Key-only sign-in. Sign-in with a statement from an OpenID Connect attester. Additionally, an invitation secret |
| Software versions | At least 2 | Some nodes on version N, some on N−1 |
| Update mirrors | At least 2 | A Hub with the `mirror` capability and an independent static mirror |
| Network | Real connections | Components on different machines or in different network namespaces with real sockets. Delays and losses are set with operating system tools |

**Sequence.**

1. The Hubs start. They exchange addresses. Mutual synchronization is checked.
2. The servers start. Each publishes to at least two Hubs.
3. The clients fetch the catalog, check compatibility and connect with each authorization method.
4. A player is banned on one server. Checked against R4-7 and R4-8.
5. One server changes its address.
6. Release N+1 is published through the repository. Staged installation. A server with players on it does not update.
7. One Hub is switched off, then returns and converges.
8. An independent verifier confirms all records collected during the test.

**Success condition.** All checks of all steps pass. No component crashes. The catalogs of Hubs with the same policy match at the end.

## 16.3 Full shutdown test of the official infrastructure

Identifier: **BT-1**. It is run at the MVP gate on the IT-MAIN test bench.

**Preparation.** The "official infrastructure" is marked out explicitly on the test bench: whatever would belong to the original developers in a real deployment.

| Official component | On the test bench |
|---|---|
| Catalog | Two initial Hubs from the distribution list |
| Authorization | The attester configured by default |
| DNS seeds | A DNS zone with records of the initial Hubs |
| Update servers | The source repository of metadata and files, and the build system. The role keys are held by team members, not on these servers |
| Website and installer | A static server with the installer |
| Code hosting | Takes no part in the operation of the network. Switched off for completeness |

Independent nodes: three Hubs (including Full Nodes of server owners), one independent attester, one independent mirror, four game servers.

**Action.** All official components are switched off at the same moment and do not come back until the test ends. The duration is at least 24 hours of real time plus an accelerated simulation of 30 days.

**Expected result.**

| Function | Expected |
|---|---|
| Catalog | Existing clients get the catalog from independent Hubs. Servers that published only to official Hubs find independent ones through address exchange and appear in the catalog |
| Connecting | Works |
| Key-only sign-in | Works |
| Sign-in with a statement | Players whose key is already linked to an account sign in without contacting an attester. New links and recovery through an external account work through the independent attester on servers that accept it. On a server that accepted only the official attester, new links to external accounts are impossible, while sign-in with a linked key and with other identifiers works ([6.9](06-players.md#69-attesters)) |
| New client | Finds the network through an invitation and through the distribution list, which contains independent Hubs. It does not find it through DNS seeds alone |
| New server | Is installed from the independent mirror and publishes to independent Hubs |
| Updates | An already published release is distributed by mirrors and gets installed. The test is run in two variants. Variant A (the team's keys are available): the team publishes a new release and fresh metadata through an independent Hub, and standard updating works (U-11). Variant B (no keys): after the timestamp expires, standard updating stops and only offline installation works (U-12) |
| Node operation | No node stops or loses functions |

**Success conditions.** Every row of the table is confirmed. The logs of all independent components contain no successful requests to the addresses that were switched off.

**Limitations.** In variant B no new official releases appear ([9.14](09-updates.md#914-issuing-new-releases-without-the-official-infrastructure)). New statements by the official attester are not issued. A client that knew only official Hubs and has neither an invitation nor any other channel does not find the network.

## 16.4 Acceptance run on a real network

Identifier: **AT-1**. It proves the main claim of the MVP under conditions close to real ones.

- At least three server owners from outside the development team, with different hosting providers, each with their own game server. At least two of them run a Full Node.
- At least six clients on different networks, including home networks behind NAT.
- After the initial setup, the development team controls none of the nodes taking part in the run.
- The duration is at least 7 days. During this time BT-1 is run for the team's nodes and one release is published.

Success condition: the catalog, sign-in, connecting and installation of the release work throughout the run. All incidents are recorded and analyzed.

## 16.5 Mandatory scenarios

| No. | Scenario | Expected result | Success condition | Limitation |
|---|---|---|---|---|
| S-1 | The official infrastructure is completely switched off | The network works on independent nodes | BT-1 | [16.3](#163-full-shutdown-test-of-the-official-infrastructure) |
| S-2 | Some Hubs are unavailable | The client switches to the remaining ones. The server restores its number of Hubs from address exchange | The catalog is obtained within at most twice the target of [14.3](14-scaling.md#143-performance-targets) | The catalog is briefly incomplete |
| S-3 | All Hubs are unavailable, a known server is running | Direct query, key check, sign-in, connection | Not a single request to a Hub | A server that changed its address cannot be found. New servers are not discovered. A valid attester statement must already be at hand |
| S-4 | A new user without an official Hub | A client with an empty list of official Hubs finds the network: (a) through an invitation, (b) through the distribution list, (c) through the DHT, (d) on the local network | In (a), the client connects and its address book is filled from the server's Hub list. In the others, the catalog is obtained | Impossible without external information. (c) and (d) come at stage P7 |
| S-5 | A malicious Hub spreads false data | Forgery and modification are rejected by signature. An outdated record is rejected by `hwm`. A hidden server is visible through other Hubs. A foreign address fails the key check. Neighboring Hubs reject the garbage | No false record is shown as valid | If all of the client's Hubs are malicious, concealment is not detected |
| S-6 | A server changes its address | The new announcement is accepted. The client finds the server by ServerID. Identity and age are preserved | The time to a successful connection is at most 60 s with an available Hub. The ServerID matches | Without a Hub and without a new link, the new address cannot be learned |
| S-7 | A player recovers an account on another device | (a) with the phrase: the same key, the same IPID. (b) by transfer from a device: the same. (c) without the phrase, with a second identifier: the same IPID, a new key linked | The game data of the test game is available in all three variants | Without the phrase and without a second identifier, only through the administrator |
| S-8 | A server uses several Hubs at the same time | The same record in all Hubs. The client shows the server once | The record hash matches in all Hubs. The failure of one Hub does not affect the others | — |
| S-9 | Different ways of integration in one catalog | Servers of the reference test game at three integration levels and with different descriptors are in one catalog. The client of one game does not offer a server of another | The compatibility check gives the right result for all pairs | There is no player authentication at L0. **The scenario checks the protocol mechanism, not the compatibility of real engines:** all adapters here are written by the authors for one test game. Real engines are checked by test R9-8 |
| S-10 | Different protocol versions | Shared capabilities work between N and N−1. A record of an unknown type passes through an old Hub. A mandatory capability is rejected by the old side with a reason | The N and N−1 matrix across all roles | N−2 is not supported |
| S-11 | A developer loses an update signing key | The remaining ones publish a new root and the next release. Clients accept | A client with the old root walks the chain automatically. A release with one signature is rejected | The number of lost keys is smaller than what makes the threshold unreachable |

## 16.6 Tests for the findings of the second revision

**Finding 1**

| No. | Check | Stage |
|---|---|---|
| R1-1 | Automated search through the specification, code and configuration: there are no record types, APIs, dependencies or terms of the components excluded by finding 1 of the first audit. The list of terms is kept in the test itself | P0 and every release |

**Finding 3**

| No. | Check | Stage |
|---|---|---|
| R3-1 | An interrupted download resumes after a restart and after a change of source. A damaged chunk is requested from another source | V4 |
| R3-2 | Incompatible adapter, disallowed source version, not enough space: the installation does not start and the operator gets the reason | V4 |
| R3-3 | The process is killed at every journal transition: the node starts on either the previous or the new version | V4 |
| R3-4 | Migration: N−1, write data, update to N, write links and bans, roll back; all data is readable | V4 |
| R3-5 | Players are present or the status is unknown: the update is postponed. With a permissive policy: it is carried out | V4 |
| R3-6 | A release with fewer signatures than the threshold is rejected | V4 |
| R3-7 | Metadata version rollback, freeze, replay, mix-and-match, excessive size: rejected | V4 |
| R3-8 | Staged rollout on 100 nodes: the share of updated nodes matches the percentage and the selection is deterministic | V4 |
| R3-9 | Separate components that exist at slice V4: the node and the Hub update independently. The client component is updated by its own updater and does not update while the game is running. **Correction of revision 2.1:** the part about adapters and the SDK was moved to R3-10, because they appear only at V5, while gate V4 required this test | V4 |
| R3-10 | An adapter is updated from its publisher's repository with its own RepoID. A node update is postponed when an adapter is incompatible. An embedded SDK below the minimum safe version produces a warning | V5 |
| R3-11 | The `boot` component: process kill and power loss at every step of replacing the launch program, on every target platform. The node starts in all cases. The new launch program finishes a node update interrupted under the old one | V4 |
| R3-12 | Release types. MANDATORY and CRITICAL count only for files in the directory of the `*-priority` role with a threshold of 3 of 5. A file with such an attribute in another role's directory is treated as REGULAR. An attempt by a role to list a file in someone else's directory is rejected. MANDATORY and CRITICAL releases are installed within the periods of [9.7](09-updates.md#97-operator-policy) with every setting of the owner, also while players are present or their number is unknown. They wait for players and the window before that. The installer says so. A mandatory release is not installed when the compatibility check fails or when the migration fails. After a failed installation of a mandatory release and after the `enforce_after` date, the node works with all its functions | V4 |
| R3-13 | Loss of records during an update. Sign-ins, links and bans are carried out continuously during the update. Every operation confirmed to a client is present in the data: after the switchover, after the primary rollback, after the fallback rollback with journal replay. Operations rejected in the `QUIESCING` state were not confirmed to the client | V4 |
| R3-14 | Emergency recovery: the state journal is damaged; the version directory is damaged; the latest data generation is damaged; everything except the keys is damaged. In all cases `crust-recover` brings the node to a working state without a network, does not change `keys/`, and the report matches what was done | V4 |
| R3-15 | Two procedures. Standard updating rejects expired metadata with any parameters and flags. Offline installation checks the root chain, thresholds and hashes, rejects a set with a missing signature and a version below the installed one, is never started automatically by the updater, and leaves an audit entry | V4 |
| R3-16 | Metadata distribution. A Hub accepts a valid `mirror/offer` from an unknown sender and rejects: a set with a missing signature, a set with an old version, a set for an undeclared RepoID, a file with a wrong hash or size. A Hub cannot serve metadata with an extended expiry. The download address from an offer passes the check of [13.5](13-threat-model.md#135-common-protection-of-outgoing-connections) | V4 |
| R3-17 | Release description file. A release without a description file, or with one of a different size or hash, is not installed and is not treated as a release without restrictions. A changed attribute with unchanged metadata is rejected. A description file in another role's directory does not give a release the MANDATORY or CRITICAL type. A source without the description file is replaced by another. An offline set without the description file is rejected. `min_secure_version` from the description file of the newest release is taken into account before a release is chosen | V4 |

**Finding 4**

| No. | Check | Stage |
|---|---|---|
| R4-1 | Identifiers of two namespaces are linked to one IPID. Game data is available when signing in with either of them | V3 |
| R4-2 | The same value in two namespaces gives two different identifiers | V3 |
| R4-3 | A foreign or replayed statement (different holder, different server, expired) is not linked. A valid statement without its holder's signature over the transcript of the current session is not accepted | V3 |
| R4-4 | An identifier linked to another account is not linked. A merge is offered | V3 |
| R4-5 | A merge keeps all bans and the history of both accounts. A merge that would lift a ban is rejected | V3 |
| R4-6 | Unlinking the last identifier is rejected. Unlinking within the delay period is rejected | V3 |
| R4-7 | Ban, unlink an identifier, sign in with it: leads to the banned account | V3 |
| R4-8 | A ban applies equally when arriving through any of three Hubs, when connecting directly and when signing in with any linked identifier | V3 |
| R4-9 | Stated limitation: a new key without links signs in as a new player. Data deletion on request keeps the retained hashes for the duration of the ban | V3 |
| R4-10 | Atomicity. The process is killed at every step of linking, unlinking and merging. After a restart, the state equals the state either before the operation or after it. In no outcome is a ban lost. An unfinished merge of game data is retried until confirmed | V3 |
| R4-11 | Unavailability of the attester and the external provider. Sign-in with a linked key works. Linking and recovery through this attester are rejected with a clear reason. The "no older than N days" policy and the grace period work according to the table in [6.9](06-players.md#69-attesters) | V3 |
| R4-12 | Change of an attester's working key. The identifier namespace and existing links are preserved. A statement of the previous generation is not accepted for a new link | V3 |
| R4-13 | Invitation secret. Two people with one invitation get different accounts. An invitation cannot be used to sign in to an existing account, to link it or to merge by it. Revoking an invitation does not affect admitted accounts, and the log shows the list of them | V3 |

**Finding 5**

| No. | Check | Stage |
|---|---|---|
| R5-1 | Creation: an independent verifier computes the same ServerID | V1 |
| R5-2 | Delegation: a record without the required right is rejected | V1 |
| R5-3 | Planned change of the working key. The ServerID is preserved | V1 |
| R5-4 | Loss of the working key, recovery with the phrase. The ServerID is preserved | V1 |
| R5-5 | Compromise: after the new generation, records of the old key are rejected and deleted, `hwm` is reset, the owner publishes immediately | V1 |
| R5-6 | Slot revocation | V1 |
| R5-7 | Loss of the whole node, recovery with the phrase on a new machine. The ServerID is preserved | V1 |
| R5-8 | Old backup: with a replaced generation, publishing is forbidden. With a valid one, `ts` continues above the known value | V1 |
| R5-9 | Several devices: slots are independent, revoking one does not affect the others | V1 |
| R5-10 | Conflicting delegations: the `disputed` state at all Hubs with any delivery order. It is cleared by a higher generation | V2 |
| R5-11 | Delegation expiry: the records are invalid. Renewal preserves the ServerID | V1 |
| R5-12 | **Full server recovery with the entire Hub network absent.** All Hubs are off. The old machine is destroyed. (a) On a new machine only the phrase, `idx` and the network identifier are entered: the ServerID matches the previous one byte for byte, and a client that has the server saved connects directly and passes the key check. (b) The same with the identity backup package: the slots, the Hub list and the configuration are restored as well. (c) The same with a data backup: accounts and bans are restored and a banned player is refused. After the Hubs are switched on, the new delegation is accepted, the previous working key is invalid and records of the previous generation are rejected. Separately: the package without the phrase does not allow a delegation to be issued | V1. Part (c) is repeated at V3 |

**Finding 6**

| No. | Check | Stage |
|---|---|---|
| R6-1 | Replacement by `ts` | V2 |
| R6-2 | Duplicate: no changes and no entry in the change log | V2 |
| R6-3 | Equal `ts`, different hash: all Hubs have chosen the record with the smaller hash and the evidence is kept | V2 |
| R6-4 | Random delivery orders of one set of records, including conflicting identity records: the final state is the same | V2 |
| R6-5 | An expired record is served neither in the catalog nor in synchronization | V2 |
| R6-6 | A tombstone hides the record and is passed to neighbors | V2 |
| R6-7 | An old version from a lagging neighbor after a tombstone is rejected, including after `hwm` has been removed by moving the clock forward | V2 |
| R6-8 | `hwm` is kept until `ts + TTLmax + Δ` and removed afterwards | V2 |
| R6-9 | Change log compaction: a cursor older than the horizon gives `cursor_reset`, a switch to the reconciliation of [4.8](04-synchronization.md#48-synchronization-mechanisms) (digests for long-lived records, a header list for short-lived ones), convergence | V2 |
| R6-10 | Database damage: empty start, `recovering` state, convergence | V2 |
| R6-11 | A partition for 24 hours of real time and for 30 days with the clock moved: convergence after it heals | V2 |
| R6-12 | A Hub with a partial scope converges with a full one on the shared game and does not store announcements and profiles of other games. It stores identity records for all subjects. A key revocation reaches a Hub with a different scope. A server changes its game: the previous profile disappears at Hubs of the previous game. After its scope is extended, a Hub obtains the current records, including those with a version equal to `hwm` | V2 |
| R6-13 | An outdated Hub backup: what has expired is removed, signatures are rechecked, after reconciliation nothing outdated is served | V2 |
| R6-14 | A `ts` from the future is rejected. A record made with a stolen key with `ts = now + Δ`, then a new delegation: the owner publishes immediately | V2 |
| R6-15 | Two Hubs with different admission have different catalogs, and the test treats this as normal. Two with the same admission converge. Presentation rules do not change synchronization responses | V2 |
| R6-16 | Malicious neighbor: false digests and invalid records during synchronization do not lead to acceptance of anything invalid | V2 |
| R6-17 | Change log generation. A Hub is restored from a copy, wiped, leaves `recovering`, is stopped by a power loss: `log_id` is new each time. A recipient with an old cursor, with a cursor beyond the head and with a cursor of another generation gets `cursor_reset` and after reconciliation has no missed changes, including those made during the reconciliation | V2 |
| R6-18 | Clock rollback. The Hub's system clock is moved back by minutes, a day, a year: an expired record does not become valid, a deleted version is not accepted, the Hub reports `clock_suspect`. The same for a node: `ts` does not decrease, signing is suspended. An inflated `t_max` is reset only by an operator command with a transition to `recovering` | V2 |
| R6-19 | Revoked and replaced delegations. A previous delegation delivered after the new one and after a revocation is rejected: immediately, at the end of the `floor` retention period and after it. An expired delegation is kept and served in synchronization according to the table in [4.5](04-synchronization.md#45-identity-records) and does not make records valid | V2 |
| R6-20 | Change of the working key. Records of the previous generation, including those signed with a stolen key with the highest allowed `ts`, are not accepted after the new delegation in any delivery order. The same for a renewal with the same key. The owner publishes immediately | V2 |
| R6-21 | Comparison of the implementation with the model. The same adversarial histories are fed to the executable model and to a real Hub. The visible states match. At least 100,000 histories | V2 |
| R6-22 | Change log with headers. The body of a record already known to the recipient is not requested. A header with an equal `(gen, ts)` and an unknown hash is requested, including when its hash is larger: the `equivocated` mark appears at all Hubs with any delivery order. Two delegations of one generation with different `ts` reach all Hubs, and the `disputed` state is the same at all of them. Both evidence records are in the change log and in `sync/heads` and are served by `sync/fetch`. A false header from a neighbor does not lead to acceptance of anything invalid. A "no" answer for an evicted hash does not stop synchronization. The cursor does not move on a failure in the middle of a batch. Identity records are requested before the others | V2 |
| R6-23 | Strict signature verification and the CBOR profile as a condition of convergence. Records with signatures from the set of edge cases and with non-canonical encoding are fed to the reference implementation and to a second verifier: the decisions match for every record. Two different valid signatures of the same content do not produce the `equivocated` mark | V1. First in the PoC, check K-2 |
| R6-24 | Postponed headers and cursors. A record rejected as `future_ts` or because of a delegation that is not known yet is accepted later without regular comparison. When a neighbor's clock is ahead by more than `Δ`, the cursor does not move. After an unclean shutdown the Hub's own cursors are reset, and records that did not reach the disk are obtained again. A tombstone is not lost in any of these cases | V2. First in the PoC, check K-6 |
| R6-25 | Evidence of double signing. After a newer version of a key appears, the `equivocated` mark reaches a Hub that has not seen the pair. With three or more signatures for the same time, all Hubs keep the same pair and the digests converge. Log compaction keeps the headers of both records of the pair. The pair is deleted at the time set in [4.4](04-synchronization.md#44-duplicates-and-sequence-conflicts) | V2 |

**Finding 7**

| No. | Check | Stage |
|---|---|---|
| R7-1 | SSRF: announcements with private, loopback and link-local addresses and with the Hub's own addresses do not lead to outgoing connections | V1 |
| R7-2 | DNS rebinding: a request to the local API and the panel with a foreign `Host` or `Origin` is rejected. A name that changes its address after the check does not lead to a connection to the new address | V3 |
| R7-3 | Amplification: a UDP response is no longer than the request for all message types | V1 |
| R7-4 | Resource exhaustion: records above the limits, deep nesting, slow connections, a flood of invalid signatures, filling the disk. Memory and disk stay within the set bounds and the node responds | V1 |
| R7-5 | Malicious signed records: control characters, writing-direction characters, mixed alphabets, links and oversized extensions are handled by the rules. Not a single link is opened | V1 |
| R7-6 | Abuse of reachability checks: the number of checks of a foreign address and of a prefix does not exceed the budget. The client does not contact addresses that failed the check | V1 |
| R7-7 | Hub address substitution: false addresses in address exchange, DNS and announcements do not lead to a node being accepted without proof of key | V1 |
| R7-8 | Malicious adapter: it cannot obtain keys through the local API, cannot exceed the rights of its token and cannot sign a record | V5 |
| R7-9 | Token interception. An L1 token does not work for another server and is not accepted twice. The test confirms the stated limitation: a stolen L1 token presented first is accepted, the real player is refused, and the event is logged. At L2 an intercepted proof does not work for another connection | V3 |
| R7-10 | Token reuse is rejected, including after a node restart and with simultaneous requests | V3 |
| R7-11 | Local API: another local user gets no access. Binding to an external interface is impossible without explicit configuration. No method returns keys | V3 |
| R7-12 | Installer: a RepoID mismatch stops the installation. A modified installation file is rejected | V4 |
| R7-13 | Supply chain: a build with a changed dependency gives a different hash and is not confirmed by a rebuilder. The build system cannot publish to stable | V4 |
| R7-14 | Malicious update: a REGULAR release signed by the threshold is not installed earlier than the delay or outside its share of the staged rollout. In manual mode it is not installed at all | V4 |
| R7-15 | Delegated authority: a command outside the slot's rights is rejected by the node. A revoked slot has no effect. Every action is in the log | V3 |
| R7-16 | Common protection of outgoing connections ([13.5](13-threat-model.md#135-common-protection-of-outgoing-connections)). For every component and every purpose in the table: forbidden address classes written directly, as a name, as IPv6 with embedded IPv4, through a redirect, and through a change of the DNS answer between the check and the connection. Not a single connection to a forbidden address. The budgets per address, prefix and initiator are respected. Static check: there are no network calls outside the common module | By slice: server checks and Hub discovery at V1, synchronization at V2, attester at V3, mirrors at V4, relay at P7 |

**Finding 8**

| No. | Check | Stage |
|---|---|---|
| R8-1 | An installation without a dialog publishes nothing | V1 |
| R8-2 | Private: no Hub has the announcement. Joining by invitation works. The invitation secret and its single use are checked | V1 |
| R8-3 | Public: the address appears in the catalog only after an explicit choice | V1 |
| R8-4 | Port forwarding is not performed without permission. With permission, only the node's ports are opened, and they are closed on shutdown | V1 |
| R8-5 | Protected: the announcement contains only relay addresses. On the client side the real address is observed neither in records nor in packets | P7 |
| R8-6 | Failure of one of two relays: clients reconnect through the second. Failure of the only one: the server is unavailable, as stated | P7 |
| R8-7 | Two relays with different operators, one of them run by the owner. A reachability check through a relay proves the server's key | P7 |
| R8-8 | Protocol structures of the first version. A client and a Hub of the MVP version accept an announcement with endpoints of kind `relay` and a `relay.announce` record; the client chooses an endpoint by priority and switches on failure. Checked on a relay simulator, which is a simple port forwarder | V1 |
| R8-9 | Leak matrix of [5.4](05-discovery-and-visibility.md#54-protected-mode). Traffic and records are captured at the Hub, at the player and at an outside observer: the real address appears neither in records, nor as the sender address of publications to a Hub, nor in status responses, nor in DNS, nor in requests for updates | P7 |
| R8-10 | The node refuses to start in Protected mode with Hub capabilities on the same identity, with port forwarding enabled, or with a name that resolves to its address | P7 |
| R8-11 | Isolation of direct access. The self-check detects an open game port and does not allow the mode to be enabled. With the ports closed, scanning the real address finds neither the node's endpoint nor the game | P7 |
| R8-12 | Failure of all relays. The server is unavailable. During the whole outage the node signs no record with a direct endpoint and does not contact a Hub directly | P7 |
| R8-13 | Transport and NAT. A test game on UDP and a test game on TCP are reachable through a relay. The server is behind NAT without port forwarding and behind simulated CGNAT | P7 |
| R8-14 | Relay abuse. An arbitrary address cannot be contacted through a relay. The response to the first packet is no longer than the request. The quotas per server and per client address are respected. Forwarding to a Hub goes only to known Hubs | P7 |
| R8-15 | Measurements. A report with the added delay and the relay load, following the method of [5.4](05-discovery-and-visibility.md#54-protected-mode), item 8, is obtained on the test bench and attached to the gate. Numbers enter the document only from this report | P7 |

**Finding 9**

| No. | Check | Stage |
|---|---|---|
| R9-1 | A mismatch of each descriptor field on its own gives `incompatible` with a reason | V5 |
| R9-2 | The absence of each field gives `unknown` | V5 |
| R9-3 | With `unknown`, automatic connection is impossible. Connection only with an explicit flag | V5 |
| R9-4 | A match of one arbitrary label without the other fields does not give `compatible` | V5 |
| R9-5 | An adapter's comparison function cannot soften the result | V5 |
| R9-6 | A record with the identifier of an unknown adapter and with a link in the extensions: no downloads, no new processes, no new files | V5 |
| R9-7 | Guarantees of the levels: an L0 server cannot require a statement. At L2, substitution on the path is detected by channel binding | V5 |
| R9-8 | Real engines. Adapters for at least two existing, unrelated multiplayer servers with different network protocols, at least one adapter written by someone other than the Crustline authors from the public SDK documentation. Servers of both are in one catalog, clients connect, and the compatibility check tells them apart. Until this test passes, compatibility with real engines is considered unconfirmed | Second part of P5, criterion of gate P9 |

**Finding 10**

| No. | Check | Stage |
|---|---|---|
| R10-1 | The dependency graph of the core contains no code of existing multiplayer engines | V5 and every release |
| R10-2 | All mandatory tests are run with the reference test game | V5 |
| R10-3 | An independent verifier with no code shared with the reference implementation passes the vectors and confirms the records of the reference implementation | P0, MVP |
| R10-4 | Fork: a network with a different network identifier and a different RepoID works in isolation without registration anywhere | MVP |
| R10-5 | The code and configuration contain no mandatory node name. Game identifiers and record types are used without registration | V1 and every release |

**Finding 13**

| No. | Check | Stage |
|---|---|---|
| R13-1 | Automated check of the document: every test identifier mentioned in the gates is defined. Every scenario is tied to a stage. Every reference to a section exists | P0 and every change of the document |

## 16.7 Scenarios by stage

A scenario is checked at the stage where all of its dependencies are implemented.

| Scenario | Depends on | Checked at |
|---|---|---|
| S-1 | Everything in the MVP | MVP gate |
| S-2 | Catalog (V1). Restoring the number of Hubs from address exchange (V2) | V1 partly, V2 fully |
| S-3 | Direct query (V1). Sign-in (V3) | V1 without authentication, V3 with it |
| S-4 | Invitations, distribution list (V1). DHT, local network (P7) | V1 variants a and b, P7 variants c and d |
| S-5 | Verification on the client (V1). Synchronization (V2) | V1 partly, V2 fully |
| S-6 | Node identity (V1) | V1 |
| S-7 | Player identity, Identity Mapping (V3) | V3 |
| S-8 | Publishing to several Hubs (V1) | V1. Repeated at P9 with a full independent Hub implementation |
| S-9 | SDK and three levels (V5) | V5. Real engines: R9-8, second part of P5 and gate P9 |
| S-10 | Forwarding of unknown types (V2). Two build versions and updating (V4) | V2 partly, V4 fully |
| S-11 | Updates (V4) | V4 |
| U-1…U-12 | Updates (V4), mirroring (V2) | V4 |
| E1–E10 | PoC components ([15.0](15-roadmap.md#150-early-proof-of-concept)) | PoC gate, before gate P0 |
| R5-12 | Node identity (V1). The part with bans requires V3 | V1, part (c) repeated at V3 |
| R8-8 | Announcement format (V1) | V1 |
| R8-5…R8-7, R8-9…R8-15 | Relay (P7) | P7 |
| IT-MAIN, BT-1, AT-1 | Everything in the MVP | MVP gate |

## 16.8 Technology choice checks by stage

Added in revision 2.2 from `tech/00-recommendation.md`, section 5. The PoC checks are listed in [15.0](15-roadmap.md#150-early-proof-of-concept). The others are below. They complement the tests of [16.6](#166-tests-for-the-findings-of-the-second-revision) and concern the reference implementation, not the protocol.

| When | Check | Related section |
|---|---|---|
| V1 | Outgoing connections go only to the checked address, without a second DNS query, for every transport in use | [13.5](13-threat-model.md#135-common-protection-of-outgoing-connections), test R7-16 |
| V1 | A node's background traffic when publishing to 5 Hubs stays within 1 kbit/s | [12.4](12-usability.md#124-minimum-resource-requirements) |
| V1 | Storage of the working key with operating system facilities: a Windows service, Linux with and without a hardware module | [3.3](03-records-and-identity.md#33-node-key-model), task R-5 |
| V1 | Installation on clean systems. The node runs for 24 hours within the limits of [12.4](12-usability.md#124-minimum-resource-requirements) | [12.1](12-usability.md#121-installation), [12.4](12-usability.md#124-minimum-resource-requirements) |
| V2 | Writing to a real disk with 10,000 and 100,000 servers | [11.7](11-protocols-and-data.md#117-hub-data-model) |
| V2 | Power loss on a Hub: change log and new `log_id`. Repeated at V3 for the node's bans and tokens | [4.8](04-synchronization.md#48-synchronization-mechanisms), test R6-17 |
| Before V3 starts | Availability of key export from the game connection on the first chosen engine | [6.8](06-players.md#68-protection-against-replay-and-relaying-at-sign-in) |
| V3 | Argon2id time and memory on weak machines | [3.1](03-records-and-identity.md#31-cryptographic-primitives) |
| V4 | All kinds of update sources, including one that stalls and one that substitutes the file | [9.5](09-updates.md#95-distribution), test R3-1 |
| V4 | Power loss at every step of an update on two file systems | [9.10](09-updates.md#910-atomic-installation-and-recovery-after-a-failure), tests R3-3, U-6 |
| V4 | Return to `boot.prev` without a human on Windows and Linux | [9.11a](09-updates.md#911a-updating-the-updater-the-launch-program-and-emergency-recovery), test R3-11 |
| V4 | Docker: new image, rollback, migration | [9.9](09-updates.md#99-separate-updating-of-components) |
| V4 | Size of the real metadata of each role with 10 releases for three platforms, and size of the release description file | [9.2](09-updates.md#92-trust-model-tuf), [9.8](09-updates.md#98-compatibility-check-before-installation) |
| V4 | Offline installation. Detached Windows code signature | [9.12a](09-updates.md#912a-standard-update-and-emergency-offline-installation), [9.5](09-updates.md#95-distribution), test R3-15 |
| Before HTTP/3 is enabled in the MVP, and before gate V4 as far as sources are concerned | Field test K-5 | [15.0](15-roadmap.md#150-early-proof-of-concept) |
| Every release from V4 on | Version `N−1` with its own SQLite works on the data of `N` | [9.11](09-updates.md#911-migration-of-local-databases-rollback-and-preservation-of-new-records) |
| V5 | Adapters without native code for two real servers in different languages | [7.5](07-adapters.md#75-local-adapter-api-on-the-server), test R9-8 |
| V5 | `libcrustline` loads into two widespread engines | [7.6](07-adapters.md#76-sdk) |
| P7 | Relay against an off-the-shelf reverse proxy and the direct path. NAT hole punching | [5.4](05-discovery-and-visibility.md#54-protected-mode), task R-2 |

---

Previous: [15. MVP, roadmap, dependencies and gates](15-roadmap.md) · [Plan index](README.md) · Next: [17. Rationale for the decisions](17-rationale.md)
