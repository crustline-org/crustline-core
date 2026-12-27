# Architecture overview

> [!NOTE]
> This document describes a design. No node, Hub or client has been released yet. This page summarizes revision 2.2 of the [architecture plan](plan/README.md), which has the details. All numbers are design targets or initial assumptions.

**Contents**

- [Design principles](#design-principles)
- [System at a glance](#system-at-a-glance)
- [Components](#components)
- [Signed records](#signed-records)
- [Server identity](#server-identity)
- [Hub synchronization](#hub-synchronization)
- [Server visibility](#server-visibility)
- [Joining a server](#joining-a-server)
- [Players, accounts and bans](#players-accounts-and-bans)
- [Engine integration](#engine-integration)
- [Updates](#updates)
- [Security model and limits](#security-model-and-limits)

## Design principles

| Principle | What it means in practice |
|---|---|
| **No required operator** | Discovery, sign-in and updates must keep working when the original team's infrastructure is switched off, as long as independent nodes exist. |
| **Verify, do not trust** | Every record is signed by its author. A client checks it no matter where it came from. |
| **Owners keep their keys** | Server and player keys are created and kept by their owners. The protocol has no operation that issues an account. |
| **Open participation** | Running a server, a Hub or a mirror requires nobody's permission. |
| **Game-agnostic** | The core contains no game-specific fields and does not depend on any engine. |
| **Private by default** | A server's address is not published unless its owner chooses to publish it. |
| **Specification first** | The specification and its conformance tests define the protocol. The reference implementation follows them. |

## System at a glance

```mermaid
flowchart TB
    subgraph player["Player's device"]
        launcher["Launcher or game"]
        sdk["Crustline client library<br/>address book, verification"]
        keys["Player keys<br/>launcher or sign-in helper"]
        launcher --- sdk
        launcher --- keys
    end

    subgraph network["Hubs run by independent operators"]
        hubA["Dedicated Hub"]
        hubB["Full Node<br/>Hub and game server"]
        hubC["Another Hub"]
        hubA <--> hubB
        hubB <--> hubC
        hubA <--> hubC
    end

    subgraph server["Game server machine"]
        node["Crustline node (crustd)<br/>keys, sign-in, accounts, updates"]
        game["Game server"]
        node <-->|local API| game
    end

    node -->|publish signed records| network
    sdk -->|query several Hubs| network
    sdk -->|verify and sign in| node
    launcher <-->|game traffic| game
```

The path from the player to the server never passes through a Hub. A client that already knows a server's identity and address can connect while every Hub is offline.

Crustline does not carry or change game traffic in the Public and Private modes. The engine's own networking stays in place. In Protected mode, a relay forwards it unchanged.

## Components

| Component | Responsible for | Not responsible for |
|---|---|---|
| **Node** (`crustd`) | Server keys, publishing, player sign-in, accounts and bans, the local API | Game logic |
| **Hub** | Accepting, verifying, storing, serving and synchronizing records | Whether the content of a record is true |
| **Engine adapter** | Reporting game state to the node and passing the sign-in result to the game | Identity keys, which it never receives |
| **Client library** | Discovery, verification, compatibility checks, sign-in | The launcher's interface |
| **Launcher or sign-in helper** | The player's keys, kept out of the game process | Decisions of the game server |
| **Updater** | Verifying, downloading, installing and rolling back releases | Deciding on regular updates, which is up to the operator |

Mirrors, attesters, relays and server lists are optional services that anyone may run. The network does not depend on any one of them.

### Node modes

The same program runs in three modes.

| Mode | Announces a game server | Stores other servers' records | Synchronizes with Hubs |
|---|:---:|:---:|:---:|
| **Game Server** | Yes | No | No, it only publishes |
| **Full Node** | Yes | Yes | Yes |
| **Dedicated Hub** | No | Yes | Yes |

A server owner can help carry the network by switching from Game Server to Full Node.

## Signed records

Everything the network distributes is a record: a small object in deterministic CBOR, signed by its author with Ed25519. Records can be verified without contacting anyone, which is why Hubs do not need to be trusted.

Each record names its type, its subject, the time it was signed and the time it expires. When two versions exist, the order comes from the author's own data and never from the order in which a Hub received them. Records dated too far in the future are rejected, so a stolen key cannot block later updates by claiming an extreme timestamp.

| Record | Purpose | Longest lifetime |
|---|---|---|
| `id.inception` | Creates an identity | No expiry |
| `id.delegation` | Gives a working key limited rights | 400 days |
| `server.profile` | Name, description, game, tags, join screen | 30 days |
| `server.announce` | Current endpoints, status and compatibility | 15 minutes |
| `project.profile` | Name, description and servers of a project. Each of the servers has to confirm it in its announcement | 30 days |
| `hub.announce` | A Hub's endpoints and capabilities | 24 hours |

A signature proves who wrote a record. It does not prove that the content is honest or safe, so clients treat the content as untrusted input.

## Server identity

A server is identified by its **ServerID**, a hash of the record that created its identity. The address, name and list of Hubs can all change while the ServerID stays the same.

```mermaid
flowchart TB
    phrase["Recovery phrase, 24 words<br/>kept by the owner, off the server"]
    root["Root key<br/>derived when needed, then erased"]
    inception["Inception record"]
    id["ServerID"]
    delegation["Delegation record"]
    working["Working key<br/>stored on the node"]

    phrase --> root
    root -->|signs| inception
    inception -->|hash| id
    root -->|signs| delegation
    delegation -->|authorizes| working
```

By default the root key is not stored on the node. The node holds a working key with limited rights and a limited lifetime. If the machine is lost or compromised, the owner uses the phrase to authorize a new working key, and the ServerID does not change. The phrase alone is enough to recover the identity, even if every Hub is offline.

The MVP does not support replacing the root key. That feature needs an independent cryptographic review first.

## Hub synchronization

Hubs pull changes from each other. Every record received this way passes the same checks as a record received from its author, so a neighboring Hub cannot introduce anything that would otherwise be refused.

1. **Change log.** A Hub reads its neighbor's log from the last known position. The log lists record headers, and the Hub requests only the records it lacks.
2. **Digest comparison.** For long-lived records, Hubs compare digests of their contents and exchange the parts that differ. They do this periodically and whenever the position is no longer valid.
3. **Header list.** For short-lived announcements, a Hub that has lost its position requests a list of current headers instead. Announcements are not compared regularly: the change log delivers them, and a Hub asks again for any header it could not accept at first. In a [measurement on three real Hubs](plan/04-synchronization.md#48-synchronization-mechanisms), no current record was lost without such a comparison.

The rules a Hub applies fall into three classes:

| Class | Question | Same on every Hub? |
|---|---|:---:|
| **Validity** | Is this record correct? | Yes |
| **Admission** | Do I store it? | No, local policy |
| **Presentation** | Do I show it, and in what order? | No, local policy |

Hubs that admit the same records are expected to converge. Hubs with different policies may differ, and that is by design. Hiding a server from a Hub's own listing does not stop that Hub from passing the record on to its neighbors.

## Server visibility

The owner chooses how the server can be found.

| | Public | Private | Protected |
|---|---|---|---|
| **Listed by Hubs** | Yes | No | Yes |
| **How players connect** | Directly | Directly, by invitation or saved server | Through a relay |
| **Who learns the real address** | Everyone | People with an invitation | Relay operators, the host and networks on the path |
| **State** | Planned for the MVP | Planned for the MVP | [First version](../crates/crustline-relay/README.md), complete after the MVP |

In Protected mode, the node opens an encrypted tunnel to each relay that the owner has named. It announces only the addresses of the relays and reaches Hubs through them. If no relay can be reached, the server is offline, and the node does not fall back to its own address.

Without an explicit choice, a server is Private. An address that was once public cannot be made secret again by changing the mode.

## Joining a server

```mermaid
sequenceDiagram
    autonumber
    participant C as Client
    participant H as Hubs
    participant N as Server node
    participant G as Game server

    C->>H: Request the server list
    H-->>C: Signed records
    Note over C: Verify, merge by ServerID,<br/>check compatibility
    C->>N: Request identity and begin sign-in
    N-->>C: Proof of server key, requirements
    C->>N: Signed response with the player's key
    Note over N: Find the account, check bans
    N-->>C: Connection details and one-time token
    C->>G: Connect with the token
    G->>N: Verify the token
    N-->>G: Player ID, bans, role hints
```

The first two steps are skipped when the client already knows the server. The diagram shows integration level L1, described [below](#engine-integration).

## Players, accounts and bans

A player has one account secret on their own device. A separate key is derived from it for each server, so two servers cannot match a player by key. The secret is held by the launcher or by a separate sign-in helper and does not enter the game process.

Each server keeps its own internal account for the player. Characters, roles and bans are attached to that account, and one account can be linked to several sign-in methods. Hubs take no part in sign-in and hold no information about players.

An **attester** can confirm that a player owns an account with an external provider. A server may ask for such a confirmation, but the protocol does not require one.

## Engine integration

The node runs as a separate process beside the game server. An adapter talks to it over a local HTTP and JSON API, so an engine needs no native code for the first two levels.

| Level | What the owner does | What the server gets |
|---|---|---|
| **L0, sidecar** | Runs the node beside the server | Listing, status and server identity. No player sign-in. |
| **L1, token** | Adds a plugin that checks a one-time token | Everything in L0, plus player sign-in, accounts and bans |
| **L2, native** | Uses the library in both server and client | Everything in L1, with sign-in bound to the game connection |

Two limits matter when choosing a level:

- **An L1 token is a bearer token.** It works once and expires after 5 minutes, but someone who steals it first can use it.
- **L2 may not be possible on every engine.** It relies on key export from the game's own encrypted connection, and some engines do not offer that. This is an [open question](technology.md#open-questions).

Information from a Hub never causes a client to download or run code. Adapters are installed only by an explicit action of the user or by a launcher's distribution.

## Updates

Updates follow [The Update Framework](https://theupdateframework.io/) (TUF), which is designed to deliver software safely through sources that are not trusted.

| Property | Meaning |
|---|---|
| **Several signatures** | A stable release needs signatures from more than one team member. One developer cannot release alone. |
| **Any source** | Hubs and mirrors can carry releases but cannot alter them unnoticed. |
| **Regular updates are optional** | The operator chooses the channel, whose signatures to trust, and when regular releases are installed. |
| **Important updates are not** | The official implementation installs critical releases within a day and mandatory ones within a week. The owner cannot turn this off. |
| **Safe failure** | A failed installation must leave the node working on either the old or the new version. |
| **No forced shutdown** | Expired or unavailable updates do not stop an installed node. |

Only the original team can issue official releases. Others may publish their own builds under their own keys, and each operator decides whom to trust.

## Security model and limits

The design assumes that any Hub, game server, player, adapter or network path may be hostile. It does not protect a device that an attacker fully controls, and it does not fix vulnerabilities in the game itself.

Some limits follow from the problem and cannot be designed away:

- A new client needs at least one address or invitation from outside the network to find it.
- If the recovery phrase and every copy of the keys are lost, the identity is lost.
- Player counts are reported by servers themselves and cannot be proven without tracking players.
- A banned player who returns with a new key, a new external account and a new address cannot be recognized.
- Important updates let the group that signs releases run code on every node of the official implementation, and so could a thief of enough signing keys. More signatures are needed for them, and nodes in Docker or in Protected mode do not take part.
- Protected mode hides an address from players and Hubs. It does not provide anonymity and does not guarantee protection from denial-of-service attacks.
- If the original team stops working, there will be no new official releases. Installed nodes are designed to keep running.

## Further reading

- [Architecture plan](plan/README.md): the full design, with reasons, tests and open questions
- [Technology](technology.md): choices behind this design and what still has to be checked
- [Roadmap](roadmap.md): the order in which it will be built
- [Glossary](glossary.md): terms used here
