# Documentation

Start with the [architecture overview](architecture.md) if you are new to Crustline.

## Available now

| Document | Read it to learn |
|---|---|
| [Architecture](architecture.md) | How the network is designed, who trusts whom, and what the design cannot do |
| [Architecture plan](plan/README.md) | Every design decision with its reasons, tests and open questions |
| [Technology](technology.md) | Which technologies were chosen, why, and what remains unproven |
| [Measurements](measurements.md) | What was measured on real servers and on one machine, and under which conditions |
| [Install a node](installation.md) | How a server owner will install and run a node, for now only in tests |
| [Hide a server behind a relay](../crates/crustline-relay/README.md) | How players reach a server whose address they do not learn, and what a relay cannot do |
| [Connect your game](sdk.md) | How a game or an engine uses the library with its C interface |
| [Device check and bans by device](device-check.md) | How a ban follows the computer and not only the key, what that costs, and what is built |
| [A panel on another machine](remote-panel.md) | How an owner lets a panel that somebody else runs manage the server, what it can do, and the protocol |
| [The keeper](player-keeper.md) | How the secret of a player stays out of reach of launchers, what that cannot prevent, and what is built |
| [Local API](local-api.md) | How a game server lets signed-in players in and removes banned ones |
| [Crustline for open.mp](../adapters/open-mp/README.md) | How players enter an open.mp server with their identity |
| [Crustline for FasterMP](../adapters/fastermp/README.md) | How bans hold at both ways into a FasterMP server |
| [Crustline for AmericasM](../adapters/americasm/README.md) | The same for an AmericasM server, without a code to type |
| [Crustline for VI:MP](../adapters/vi-mp/README.md) | How bans hold at both ways into a VI:MP server |
| [Roadmap](roadmap.md) | What gets built, in what order, and what each stage has to prove |
| [Specification index](spec/README.md) | Which protocol documents are planned |
| [Glossary](glossary.md) | What the project's terms mean |
| [Second client](../client-ts/README.md) | How the sign-in was checked with a second language and a substituted certificate |
| [Synchronization models](../model/README.md) | Which synchronization rules were checked on random histories, and what failed |

## Planned

| Document | Expected |
|---|---|
| Protocol specification, CRUST-1 to CRUST-10 | Stage P0 |
| Guide for Hub operators | With the MVP |

## Layout

```text
docs/
├── README.md         this index
├── architecture.md   overview of the design
├── technology.md     technology choices and their reasons
├── roadmap.md        stages and what each one proves
├── installation.md   guide for owners of game servers
├── measurements.md   results and their conditions
├── images/           pictures of the README
├── sdk.md            guide for developers of games
├── local-api.md      guide for game servers and adapters
├── glossary.md       terms
├── plan/             the full architecture plan, one file per section
└── spec/
    └── README.md     index of the protocol specification
```

## Writing conventions

- Everything in this repository is written in English.
- State clearly whether something is planned, implemented or tested. Do not present a target as a measurement.
- Use the terms from the [glossary](glossary.md), and add new ones there.
- Write diagrams in [Mermaid](https://mermaid.js.org/), so they can be reviewed as text and render on GitHub.
- The specification defines the protocol. Other documents explain it and link to it.
