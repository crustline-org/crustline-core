# 2. Architecture

## 2.1 What exactly is distributed

The choice of topology follows from the properties of the data, not the other way round.

1. **There is little data.** 100,000 servers with a 1 KiB live announcement each amount to about 100 MiB. **[ASSUMPTION]** about the record size.
2. **Each record has one author.** A server writes only about itself.
3. **Browsing and filtering are needed**, not only lookup by a known key.
4. **There are orders of magnitude more readers than authors.** Readers are often behind NAT and connect briefly.

## 2.2 Comparison of topologies

| Criterion | Centralized | Federation with a home node | Gossip mesh on all nodes | DHT | Hybrid (chosen) |
|---|---|---|---|---|---|
| Survival without the project's authors | No | Yes | Yes | Yes | Yes |
| Browsing and filtering | Excellent | Excellent | Requires a full index at every node | Lookup by key only | Excellent, on the Hub |
| Resistance to Sybil attacks | Not applicable | Node policy | Weak | Weak, a key's neighborhood is cheap to capture | Hub and client policy |
| Resistance to Eclipse attacks | Not applicable | Medium | Weak for new nodes | Weak | Medium, strengthened by diversity of sources |
| Operation behind NAT | Client needs nothing | Client needs nothing | Node needs incoming connections | Node needs incoming connections | Client and light server need nothing |
| Cost of an independent implementation | Low | Low | High | High | Low |
| Load on the game server | Minimal | Minimal | Noticeable | Noticeable | Minimal |
| Censorship by one operator | Complete | Within the node, but the server is tied to it | Difficult | Difficult | Only in its own Hub |

## 2.3 Decision

**[DECISION]** Four layers.

1. **Data:** self-certifying signed records. They can be verified without contacting anyone.
2. **Storage and search:** the Hub. It stores the whole catalog or part of it and answers queries.
3. **Reconciliation:** pull synchronization between Hubs over HTTPS and exchange of Hub addresses.
4. **Initial discovery:** several independent channels ([5.2](05-discovery-and-visibility.md#52-initial-discovery)).

Rejected options and reasons:

- **Pure DHT.** Solves lookup by key in a set that fits on nobody's machine in full. Here the set is small and browsing is what is needed. A small DHT of our own is vulnerable to capture of a key's neighborhood.
- **Gossip mesh on all nodes.** Forces every game server to maintain p2p connections and evaluate peers. At this volume of data it has no advantage over synchronization between Hubs.
- **Federation with a home node.** Ties the server to an operator.
- **Global log with consensus.** A common order of records is not needed, because each record has one author.

The accepted cost: a client will not see in the catalog anything that is missing from every Hub it queried. This is offset by direct connection, invitations, saved servers and a Full Node mode enabled by a single setting.

## 2.4 System diagram

```text
 PLAYER'S DEVICE                           GAME SERVER MACHINE
 +----------------------------+            +--------------------------------------+
 | Launcher or game           |            | Game server (any engine)             |
 |   |                        |            |   ^                                  |
 |   v                        |            |   | local adapter API                |
 | Client SDK and helper      |            |   v                                  |
 |  - keys: outside the game  |            | Crustline node (crustd)              |
 |  - Hub address book        |            |  - server keys                       |
 |  - signature verification  |            |  - node endpoint (player sign-in)    |
 |  - compatibility check     |            |  - internal accounts and bans        |
 +----------------------------+            |  - publishing of records             |
     |          |        |                 |  - updates under the owner's policy  |
     |          |        |                 +--------------------------------------+
     |          |        |  (3) direct query and sign-in, no Hub         ^   |
     |          |        +-----------------------------------------------+   |
     |          |  (4) engine's game traffic, untouched by Crustline         |
     |          +--------------------------------------------------------> game server
     |                                                                       |
     | (2) catalog query to several Hubs            (1) the same signed records
     v                                                                       v
 +-------------------+  sync + address exchange  +-------------------+   +-------------------+
 | Dedicated Hub A   | <-----------------------> | Full Node B       |<->| Hub C             |
 | operator 1        |                           | Hub + game server |   | another impl.     |
 +-------------------+ <-----------------------------------------------> +-------------------+

 OPTIONAL SERVICES (anyone can run any of them, none is mandatory):
   Attester     - confirms ownership of a third-party account
   Mirror       - serves update metadata and files
   Relay        - relays a server's traffic in Protected mode
   List         - a signed feed of statements about servers
```

The property that survivability rests on: path (3) does not pass through a Hub. A client that knows the ServerID and the address connects without a Hub.

The player's key is held by the launcher or a separate helper, not by the game process ([7.6](07-adapters.md#76-sdk)).

## 2.5 Node modes

A single program, `crustd`, runs in three modes. The mode determines which capabilities are enabled.

| Mode | Announces a game server | Stores other nodes' records | Answers catalog queries | Synchronizes |
|---|---|---|---|---|
| **Game Server** | Yes | No | Only about itself | No, publishes only |
| **Full Node** | Yes | Yes | Yes | Yes |
| **Dedicated Hub** | No | Yes | Yes | Yes |

Hub capabilities are announced as strings: `catalog`, `sync`, `pex`, `mirror`, `attest`, `relay`, `lists`. The first three are mandatory for a Hub.

## 2.6 Components and responsibilities

| Component | Responsible for | Not responsible for |
|---|---|---|
| **Node (crustd)** | Server keys, publishing, the node endpoint, player sign-in, internal accounts and bans, the local API | Game logic |
| **Hub** | Accepting and verifying records, storage, queries, synchronization, address exchange, local policy | The truth of record content |
| **Engine adapter** | Translating engine state into metadata, the compatibility descriptor, passing the sign-in result to the game | Identity keys. The adapter does not receive them |
| **Client SDK** | Discovery, merging and verification, compatibility, sign-in. The player's key is held by the launcher or the sign-in helper, not by the game process ([7.6](07-adapters.md#76-sdk)) | The launcher's interface |
| **Updater** | Verifying metadata, downloading, installing, rolling back | The decision to update. The operator makes it |
| **Mirror** | Serving update metadata and files | Their content. A mirror cannot change it |
| **Attester** | Confirming ownership of a third-party account | Admission to a server. The server decides that |
| **Relay** | Relaying a server's traffic in Protected mode | The content of the traffic |
| **List publisher** | A signed feed of statements | Enforcement. Subscribing to a list is voluntary |

## 2.7 Protocol versioning

- The record envelope carries a major version `v`. It changes only with an incompatible change to the envelope or the cryptography.
- Everything else evolves through **capabilities**: strings such as `crustline.auth.pid/1`. The parties use the intersection. A capability can be marked as mandatory.
- A Hub must store and forward records of types unknown to it, within limits, if the envelope is well-formed and the signature is valid.
- The reference implementation supports major versions N and N−1 for at least 12 months after the release of N. **[ASSUMPTION]** about the period.
- The version of the game protocol is not the version of Crustline. It is part of the compatibility descriptor ([7.3](07-adapters.md#73-compatibility-descriptor)).
- A node may refuse to work with a version or algorithm recognized as insecure. The protocol has no "disable" command.

---

Previous: [1. Goals, principles and scope](01-goals.md) · [Plan index](README.md) · Next: [3. Records and node identity](03-records-and-identity.md)
