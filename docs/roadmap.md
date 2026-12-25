# Roadmap

> [!NOTE]
> No stage has been completed. This page gives the order of work without dates. The [architecture plan](plan/15-roadmap.md) has the pass criteria for each stage and rough effort estimates.

```mermaid
flowchart LR
    PoC["PoC<br/>Early experiment"] --> P0["P0<br/>Specification"]
    P0 --> P1["P1<br/>Core network"]
    P1 --> P2["P2<br/>Full Node and sync"]
    P1 --> P3["P3<br/>Player sign-in"]
    P0 --> P4["P4<br/>Updates"]
    P2 --> P4
    P3 --> P5["P5<br/>Minimal SDK"]
    P2 --> MVP(["MVP acceptance"])
    P4 --> MVP
    P5 --> MVP
    MVP --> Later["P6 to P9<br/>After the MVP"]
```

Arrows show what must be finished first. Work on the proof of concept and the specification overlaps, and work on updates starts together with P1.

## Proof of concept

A small experiment on real machines run by different people. It includes two Hubs, one server node, a command-line client, signed updates and a second record verifier.

It has to show that:

- a server published to two independent Hubs can be verified without trusting either;
- a player can sign in with a key, and a replayed sign-in is refused;
- the ServerID survives a new address, a new working key and a move to another machine;
- a release with too few signatures is refused;
- the network keeps working for at least 24 hours after the "official" Hub, update server and domain are switched off.

If a design decision fails, the design changes before the MVP begins. The experiment also includes the technical checks listed in [Technology](technology.md#what-the-proof-of-concept-has-to-check). A field test on real home and mobile networks is [postponed](technology.md#postponed-network-field-test) and is not required for this stage.

## MVP

The MVP has to prove one statement: **independent server owners can run the whole network without the original developers' infrastructure.** That covers the server list, player sign-in, connection and updates.

| Slice | Stage | What works afterwards |
|---|---|---|
| **V1** | P1 | Signed records, publishing to several Hubs, server list, direct connection, invitations, Public and Private modes |
| **V2** | P2 | Full Nodes, synchronization between independent Hubs, recovery |
| **V3** | P3 | Player sign-in, accounts and bans |
| **V4** | P4 | The complete update system, distributed through Hubs |
| **V5** | P5, first part | Minimal SDK with a C interface, a reference test game and compatibility checks |

Each slice has to be a working system that passes its own acceptance check.

## After the MVP

| Stage | Focus |
|---|---|
| **P5, second part** | More language bindings, packages and adapter documentation |
| **P6** | Root key replacement and advanced player identity, after an independent review |
| **P7** | Larger scale, NAT traversal, relays and Protected mode. A [first version](../crates/crustline-relay/README.md) of the last two exists |
| **P8** | Reputation, trust lists and moderation tools |
| **P9** | Independent implementations and shared governance of the protocol |
