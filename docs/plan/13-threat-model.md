# 13. Threat Model

## 13.1 Adversary model

**Assets:** identity keys of servers and players, internal accounts and bans, integrity of the catalog, availability of discovery, privacy of players, real addresses of servers, integrity of updates.

**Adversaries:** the operator of a malicious Hub, the operator of a malicious game server, a malicious player, an outside attacker with a botnet, an attacker on the transmission path, an insider among the team members with keys, the author of a malicious adapter, an administrator with delegated rights, a local process or user on the same machine, a web page in the operator's browser.

**Main rule.** A valid signature confirms the author of a record. It does not confirm the author's honesty and does not make the content safe. The content of any record, including a correctly signed one, is handled as untrusted input.

**Outside the model:** an adversary in full control of the user's device, and vulnerabilities of the game and the engine themselves.

## 13.2 Threats kept from the first revision

| No. | Threat | Measures | Residual risk |
|---|---|---|---|
| T-1 | Malicious Hub: forgery, concealment, outdated records, tracking of requests | Signatures. Querying several diverse Hubs. `hwm` on the client. Direct query to the server | Concealment of a server from a user whose Hubs are all colluding. Tracking of client addresses and requests |
| T-2 | Malicious game server | A separate player key for each server. ServerID in the sign-in transcript. Declarations and lists | The server sees the player's address and behavior and fully controls its own game data |
| T-3 | Compromise of the official infrastructure | None of it is part of the trust path | New users who got the installer from a captured source (T-32) |
| T-4 | Sybil | Reachability check, quotas per address and prefix, quarantine, only trusted statements are counted | An attacker with a large number of real addresses |
| T-5 | Eclipse | Diversity of sources, long-lived address book entries, several discovery channels | A new client without an anchor ([5.2](05-discovery-and-visibility.md#52-initial-discovery)) |
| T-6 | DDoS | Hubs are interchangeable. Read caching. Rate limits. Private and Protected modes | In Public mode the address is public. A volumetric attack on a specific address can be dealt with only at the network level |
| T-7 | Catalog substitution | Signatures, version order, expiry, deduplication, lookalike warning | A lookalike deceives a user who ignores the warnings |
| T-8 | Theft of a player account | Protection of the secret on the device. Linking a second identifier. A delay on unlinking | Malware on an unlocked device. In the basic profile, theft of the secret equals theft of the key ([6.3](06-players.md#63-life-cycle-of-a-player-key-in-the-basic-profile)) |
| T-9 | Network partitions | Each part works. Reconciliation after the partition heals | The catalog is incomplete during the partition |
| T-10 | Spam | Size and rate limits, local admission, only trusted publishers are counted | Hub resources spent on signature verification (T-24) |
| T-11 | Inflated player counts | The "reported by the server" label, cross-checking of channels | Cannot be fully eliminated |
| T-12 | Leak of personal data | A Hub does not store player data. A server stores only its own identifiers. Attester pseudonyms are bound to the server | A leak at an attester reveals the links between external accounts and servers. A leak at a server reveals the addresses and data of its players |
| T-13 | Loss of keys | Phrase, slots, linking several identifiers | Losing everything at once is irreversible |
| T-14 | Malicious attester | The server chooses its attesters. A separate namespace for each | An attester can impersonate any external account to the servers that trust it |
| T-15 | Time manipulation | The author sets the order. The verifier limits it from above. The node compares its time with several Hubs | A node with a wrong clock temporarily sees an incomplete catalog or cannot publish |
| T-16 | Blocking at the network level | Several discovery channels, ordinary HTTPS, manual entry | The protocol is not a censorship circumvention tool |
| T-17 | An error in the identity rules | Only standard primitives. Audit before implementation. A simplified profile in the MVP | Unknown vulnerabilities |
| T-18 | Capture of project governance | Open specification, the right to fork, the operator chooses the root of trust | A split of the ecosystem |

## 13.3 Threats added in the second revision

| No. | Threat | Scenario | Measures | Residual risk |
|---|---|---|---|---|
| T-19 | **SSRF** | A record makes a Hub, node or attester contact an internal address | A Hub does not download any URL from records. The only outgoing request based on record data is the reachability check, and it: goes only to the address and port from the announcement; is forbidden for private, loopback, link-local and multicast addresses and the CGNAT range; is forbidden for the Hub's own addresses; uses only the Crustline handshake, without arbitrary paths and without redirects; is limited in time and volume. Profile images are given by hash, not by URL. An attester contacts only preconfigured provider addresses | A Hub on a local network whose operator has allowed private addresses |
| T-20 | **DNS rebinding** | A page in the operator's browser contacts the local API or the panel through a substituted name. A name in an announcement changes its address between the check and the connection | By default the local API is on a Unix socket or a named pipe, which a browser cannot reach. When working over loopback: the `Host` header is checked against a list, a token is mandatory, cross-origin requests are forbidden, `Origin` is checked. The panel: a random port and a one-time code. During a reachability check the name is resolved once, the address is checked for admissibility, and that very address is used | Browser extensions and local malware are outside the model |
| T-21 | **Reflection and amplification** | A Crustline endpoint is used to amplify an attack on a third party through a spoofed sender address | A UDP response is no longer than the request. Any response larger than the request requires a prior exchange of a one-time value that confirms the address. Everything voluminous goes over TCP or QUIC, where the address is confirmed. Reachability checks are limited (T-25) | The request traffic to the node itself. It is not amplified |
| T-22 | **Exhaustion of memory, disk and network** | Large or numerous records, slow connections, deeply nested structures, endless responses | Hard limits on the size of every record and every field. A nesting depth limit when parsing. Streaming parsing with a limit. Storage quotas per subject, address and prefix. Eviction order when the disk fills up: first what has expired, then records without statements from trusted parties, then the newest identities. A limit on the number of connections, and timeouts. Paginated synchronization responses. A limit on the size of decompressed data. A limit on the number of slots and proofs per identity | An attacker with many addresses uses up the quotas. Dealt with by local policy |
| T-23 | **Malicious signed records** | A correctly signed record contains a lie, control characters, deceptive text, someone else's address or a link to something malicious | The content is treated as untrusted. Text is sanitized: control characters and characters that change the writing direction are forbidden, and mixed alphabets in a name produce a warning. Links are not opened automatically. Extensions are opaque and limited in size. An address from a record is checked by a handshake before connecting | A lie in the description and metadata remains a lie. Only lists and users catch it |
| T-24 | **Expensive verification as an attack** | A flood of records with invalid signatures loads the processor | Cheap checks come before expensive ones: size, format, expiry, rate limit per address, then the signature. Verification results are cached by hash | A distributed flood from many addresses |
| T-25 | **Abuse of reachability checks** | A Hub is used as a scanner or as a source of traffic toward a victim | A check without further conditions goes only to the address the publication came from. For any other address, including a relay address, there is at most one check per address per interval for the whole Hub and a shared budget per network prefix. One attempt, small volume. Ports on the forbidden list are not checked | Single handshake packets to someone else's address within the budget |
| T-26 | **The catalog as a source of traffic toward a victim** | A record states the victim's address and clients contact it en masse | A Hub shows only records that passed the reachability check with proof of key. A client does not contact every server in the catalog: it pings only the visible page and only with a small packet | A server that passed the check and then handed the address to someone else. The announcement lifetime limits the window to 15 minutes |
| T-27 | **Hub address substitution** | False Hub addresses in address exchange, in DNS seeds, in server announcements | A Hub's identity is its key, not its address or name. Any address is a candidate until the handshake. A Hub's record is signed. DNS seeds and hints from announcements are not trusted | The attacker runs real Hubs of their own. That is T-1 and T-5 |
| T-28 | **Malicious adapters** | An adapter steals keys, falsifies the status, executes arbitrary code | Adapters of levels L0 and L1 run as a separate process with minimal rights. The local API does not hand out keys. An adapter's token is limited by a list of rights. An adapter does not sign records. Installation only by an explicit action, with verification against the repository of a publisher from the trust set. No automatic download based on data from a Hub ([7.4](07-adapters.md#74-no-automatic-loading-of-adapter-code)) | An L2 adapter runs inside the game process with its rights. An adapter can report a false status and, for its own game, a false check result |
| T-29 | **Interception of one-time tokens** | An attacker on the path of the game connection reads the token and uses it before the player | The token is single-use and lives for 60 seconds. It is issued over a protected connection to the node. It is bound to the server. Level L2 does not use a transmitted token at all | **An L1 token is a bearer token.** Whoever intercepts it and uses it before the player signs in under the player's account. There is no protection against this at level L1: it requires proof of possession of a key within a protected game session, that is, L2 ([11.6](11-protocols-and-data.md#116-one-time-sign-in-token-l1)). The limitation is stated in the guarantee table of [7.1](07-adapters.md#71-integration-levels-and-their-guarantees) |
| T-30 | **Token reuse** | A token is presented twice, including after a node restart | Redemption at the first check in a single atomic operation. The store of redeemed tokens survives a restart. If it is lost, all tokens issued before the restart are rejected | None within the model |
| T-31 | **Unauthorized access to the local API** | Another local user, a container, malware, a web page | A Unix socket with rights only for the service user, or a named pipe with an access list. Binding to external interfaces is forbidden by the default configuration. A separate token with a list of rights for each consumer. No method returns keys. The measures of T-20 for loopback mode | A process running as the same user as the node |
| T-32 | **Compromise of the installer** | The installation script or the installation file is substituted | The installer is signed and verified by the RepoID, which is compared through independent channels ([9.4](09-updates.md#94-obtaining-the-root-of-trust-safely-for-the-first-time)). "Download and execute" is not the only method. The installation script is minimal: verify and run the signed file. The script's hash is published in independent places. Reproducible build | A user who did not compare the RepoID |
| T-33 | **Supply chain attack** | A malicious dependency, capture of the build system, substitution of source code | Pinned versions and hashes of dependencies. A minimum of dependencies, and their review. The source code of dependencies in the release archive. Reproducible build and independent rebuilders. The build system does not have the stable keys. Mandatory review by a second person. Signed release tags. A list of components in every release | Malicious code that passed review. A vulnerability in a dependency before it is discovered |
| T-34 | **Malicious updates** | A release with malicious code is signed by a threshold of keys | A threshold of signatures from different team members, raised for the MANDATORY and CRITICAL types, which bypass the delay and the owner ([9.6](09-updates.md#96-channels-thresholds-and-release-types)). An installation delay and staged rollout for REGULAR. Independent rebuilders. Manual mode for REGULAR at the operator's choice. Rollback | Collusion or compromise of the group that signs MANDATORY and CRITICAL releases reaches every node of the official implementation. Accepted by the project owner ([0.9](00-revision-summary.md#09-decision-on-important-updates)) |
| T-35 | **Abuse of delegated authority** | A server administrator, Hub employee or slot key holder exceeds their rights | Every delegation contains a list of rights and an expiry. Administrative commands are signed with the key of their own slot and checked by the node, not by an intermediary. An append-only action log. The root can revoke a slot. Linking and merging of accounts by an administrator is logged together with who did it | Actions within the granted rights. An administrator with the right to ban can ban unfairly: this is a matter for the server owner |

The measures against threats T-19, T-20, T-25, T-26 and T-27 are implemented in all components by the common mechanism of section [13.5](#135-common-protection-of-outgoing-connections).

## 13.4 Summary of residual risks that cannot be eliminated

They are collected in section [0.5](00-revision-summary.md#05-what-cannot-be-solved-technically). Each of them either follows from the conditions of the task or is a property of networks and devices rather than of the protocol.

## 13.5 Common protection of outgoing connections

**[DECISION of revision 2.1]** In revision 2, protection against SSRF and DNS rebinding was described for the reachability check. It is now a common mechanism. In the reference implementation it is a single module through which **every** outgoing connection of every component passes: node, Hub, mirror, relay, attester, client. Bypassing the module is considered an error and is checked in CI by forbidding the direct use of network calls outside it.

**Rules of the module.**

| No. | Rule |
|---|---|
| E1 | **Address classification.** Forbidden: loopback, private ranges, link-local, the CGNAT range, broadcast and multicast addresses, documentation and reserved addresses, addresses of cloud metadata services, the machine's own addresses, IPv4 addresses inside IPv6 in any notation. The list is normative and is part of the specification |
| E2 | **One name resolution.** The name is resolved, all addresses obtained pass E1, and the connection is made to a checked address. There is no second resolution between the check and the connection. This closes DNS rebinding |
| E3 | **Redirects are not followed.** A redirect response is treated as an error |
| E4 | **The purpose determines what is allowed.** Each purpose has its own protocol, ports, response size limit, time limit and budget (table below) |
| E5 | **Budgets.** Limits per address, per prefix (/24 for IPv4, /48 for IPv6) and per initiator: the party whose data caused the request |
| E6 | **Proof of key first.** Where the other party has an identity, substantive exchange begins only after its key has been checked |
| E7 | **Local networks only explicitly.** Operation on a local network is enabled by the operator with a separate parameter listing the allowed ranges |
| E8 | **Protected mode.** All of the node's outgoing connections go through a relay or are forbidden ([5.4](05-discovery-and-visibility.md#54-protected-mode)) |
| E9 | **Log.** The module's refusals are recorded with the purpose and the initiator |

**Purposes.**

| Purpose | Where the address comes from | Who can influence it | Special restrictions |
|---|---|---|---|
| Reachability check of a game server | Server announcement | Any record author | Without conditions, only to the address the publication came from. Any other address only after an exchange of a one-time value. A small budget per prefix. One request, limited response |
| Hub discovery and address exchange | `hub.announce` records, DNS seeds, lists | Any Hub, the DNS owner | An address is a candidate until the handshake. The number of new candidates per period is limited |
| Synchronization | Accepted neighbors | A neighbor | Limits on response size and number of records. Only after the neighbor's key has been checked |
| Update mirrors | Configuration, metadata, Hub announcements, `mirror/offer` offers | Any sender of an offer | The size is known from the signed metadata. Download only for declared RepoIDs. A budget per sender of an offer |
| DNS | Names from records and configuration | The record author | Names from records are resolved only where necessary. Length, number of queries per author and waiting time are limited. The node's own resolver does not expose internal zones: names without a dot and internal suffixes are not resolved |
| Relay: forwarding to a Hub | `hub.announce` records | A server behind the relay | Only to addresses of known Hubs. A quota per server |
| Relay: forwarding to a server | A tunnel established by the server | A client | The client does not set the destination address |
| Attester: request to an external provider | Only the attester's configuration | Nobody from outside | The provider's addresses are set by the operator. Addresses from client requests are not used. The return address is checked against the operator's list |
| Client: request to a server or Hub | Verified records, an invitation | The record author, the invitation author | The client contacts only endpoints from a valid announcement or invitation. Links from text fields are not opened automatically |
| Port forwarding | The local network gateway | The local network | Only with the owner's permission. Only the default gateway address |
| Any other request based on untrusted data | — | — | Forbidden until a purpose is defined for it in this table |

Checked by test R7-16: the matrix "purpose × forbidden address class × bypass method" for every component.

---

Previous: [12. Usability](12-usability.md) · [Plan index](README.md) · Next: [14. Scaling and performance](14-scaling.md)
