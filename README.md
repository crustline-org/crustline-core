<div align="center">

# Crustline

**Decentralized multiplayer infrastructure for game servers, launchers and engines.**

An open protocol and a reference implementation for server discovery, player sign-in and software updates, designed so that no single operator is required, including its original developers.

[Architecture](docs/architecture.md) · [Full plan](docs/plan/README.md) · [Technology](docs/technology.md) · [Roadmap](docs/roadmap.md) · [Specification](docs/spec/README.md) · [Glossary](docs/glossary.md)

</div>

> [!IMPORTANT]
> **Crustline is at the design stage.** No node, Hub or client has been released, and there is nothing to install yet. Performance and resource figures are targets, not measurements.

## Why Crustline

Multiplayer games usually depend on a master server that somebody has to keep running. When it goes away, the server list goes with it, and often sign-in and updates too.

Crustline is designed to remove that dependency. Servers sign their own records, anyone can run a directory, and clients verify what they receive instead of trusting whoever sent it. The project's measure of success is a network that independent server owners keep running after the original team's infrastructure has been switched off.

## What it is designed to do

| Area | Design goal |
|---|---|
| **Server identity** | A server is identified by a key its owner holds, not by an address or a directory account. It can change its IP address or host and keep its identity. |
| **Discovery** | Servers publish the same signed record to several independent directories, called Hubs. Clients query several Hubs and merge the results. |
| **Direct connection** | A player who has an invitation or a saved server can connect without any Hub. |
| **Player sign-in** | Players prove possession of a key. Each server sees a different key, so servers cannot match players by it. |
| **Updates** | Releases need signatures from several people. Any Hub or mirror can distribute them, and the server owner decides when to install. |
| **Engine support** | A separate process runs beside the game server and offers a local HTTP API, so most engines can integrate without native code. |

Crustline does not handle game state replication, game logic, anti-cheat, matchmaking, voice chat, or game and mod downloads. Those stay with the game.

## How it fits together

```mermaid
flowchart LR
    subgraph player["Player's device"]
        client["Launcher or game<br/>with Crustline client"]
    end

    subgraph hubs["Independent Hubs"]
        hubA["Hub A"]
        hubB["Hub B"]
        hubA <-->|sync| hubB
    end

    subgraph host["Game server machine"]
        node["Crustline node<br/>(crustd)"]
        game["Game server<br/>(any engine)"]
        node <-->|local API| game
    end

    node -->|"1. publish signed records"| hubs
    client -->|"2. browse servers"| hubs
    client -->|"3. verify and sign in"| node
    client <-->|"4. game traffic"| game
```

Hubs take part only in steps 1 and 2. Sign-in and game traffic go directly between the player and the server.

The [architecture overview](docs/architecture.md) explains each part, what it is trusted with, and the limits of the design. The [architecture plan](docs/plan/README.md) has every decision in detail.

## Planned technology

| Area | Choice |
|---|---|
| Node, Hub and client library | Rust, with a C interface for the library |
| Game integration | Separate `crustd` process with a local HTTP and JSON API |
| Network | HTTPS over TLS 1.3 with HTTP/2; HTTP/3 as an optional second path, subject to field tests |
| Records | Deterministic CBOR, signed with Ed25519 |
| Storage | SQLite |
| Updates | The Update Framework (TUF) with threshold signatures |

The reasons, and what still has to be proven, are in [Technology](docs/technology.md).

## Project status

| Stage | Status |
|---|---|
| Architecture | [Revision 2.2](docs/plan/README.md) |
| Protocol specification | Early drafts in progress |
| Proof of concept | In progress, no results yet |
| MVP | Not started |

The next milestone is a small proof of concept on real machines, meant to test the riskiest decisions before the main work begins. See the [roadmap](docs/roadmap.md).

## Documentation

| Document | What it covers |
|---|---|
| [Architecture](docs/architecture.md) | Components, identity, synchronization, sign-in, updates and known limits |
| [Architecture plan](docs/plan/README.md) | The full plan: decisions, reasons, tests, gates and open questions |
| [Connect your game](docs/sdk.md) | The library for games and engines, with a C interface |
| [Technology](docs/technology.md) | Technology choices, reasons, risks and open checks |
| [Roadmap](docs/roadmap.md) | Proof of concept, MVP slices and later stages |
| [Specification](docs/spec/README.md) | Planned protocol documents, CRUST-1 to CRUST-10 |
| [Glossary](docs/glossary.md) | Terms used across the project |

The [documentation index](docs/README.md) lists what is still to come.

## License

The node and Hub are licensed under the [Apache License 2.0](LICENSE). The [library for games](docs/sdk.md) is available under MIT or Apache-2.0, the protocol specification is under CC BY 4.0, and everything else in this repository is under Apache-2.0. See [Licensing](LICENSING.md) for details.
