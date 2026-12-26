# Crustline relay

Forwards players to game servers whose address nobody should know. Players see only the address of the relay. The server opens a tunnel to the relay by itself, so no port has to be open on the machine of the game.

> [!WARNING]
> This is an experiment. The messages between node and relay will change.

```mermaid
flowchart LR
    player["Player"] -->|"game UDP, sign-in TCP"| relay["Relay<br/>known address"]
    node["Node and game<br/>hidden address"] -->|"opens the tunnel"| relay
    relay -->|"signed records"| hub["Hubs"]
```

## Who learns the address of the server

| | Learns it |
|---|---|
| Players, Hubs, and everyone who reads the records | No |
| Whoever runs the relay, its hosting provider, and the networks between the relay and the server | **Yes** |

So run the relay yourself, on another machine than the game, or choose somebody you trust.

What a relay cannot do:

- **Make an old address secret.** If the address was public before, others may have saved it. Get a new one from your hosting provider first.
- **Stop an attack.** The relay takes the flood in place of your server. If it is overwhelmed, players cannot join. Name a second relay to have another way in.
- **Hide other traces.** A web site, a DNS name or a voice server at the same address still gives it away. So does an open game port, which can be found by trying all addresses. Let the game listen only on `127.0.0.1`, or close its port in the firewall.

## Run a relay

You need a machine with a public address, near your server or on the way to your players, because the detour is what players notice most.

```sh
cargo build --release -p crustline-relay
target/release/crustline-relay --server <ServerID>
```

The relay prints its address for the node, such as `<address of this machine>:7445#<RelayID>`. The RelayID is the fingerprint of the key in `relay.key`. The node talks to nobody else, so keep this file when you move the relay.

| Open in the firewall | For |
|---|---|
| UDP 7445 | Tunnels of nodes |
| TCP and UDP 7000 to 7999 | Players. Each server gets two ports and keeps them, also after a restart |

`--server` can be repeated. With `--everybody`, any server may use the relay, up to 100 at the same time. `--help` lists all options.

If the relay says at the start that the system gives a socket little memory, allow more on Linux. Otherwise packets can get lost when many arrive at once:

```sh
echo 'net.core.rmem_max = 4194304
net.core.wmem_max = 4194304' | sudo tee /etc/sysctl.d/60-crustline-relay.conf
sudo sysctl --system
```

On a machine with several addresses, name one of them with `--listen`. Otherwise answers to players could leave from another one.

## Use it for a server

On an installed node, choose *Protected* in the settings of the owner panel, or edit `config/crustd.toml`:

```toml
visibility = "protected"
address = "127.0.0.1:27015" # where the node reaches the game, never published
relays = ["203.0.113.5:7445#<RelayID>"]
```

The [README of the node](../crustline-node/README.md#protected-server) describes what changes for the server.

## What it costs

On one machine with 4 cores, where the players, the game, the node and the relay share the processor:

| | Direct | Through the relay |
|---|---:|---:|
| Added delay, median, 100 to 500 players | | 0.2 to 0.6 ms |
| Packets lost, up to 1000 players and 100,000 packets a second | 0 | 0 |
| Packets lost on a line that loses 1% each way | 2.03% | 1.89% |
| One download over TCP | 13.2 Gbit/s | 2.7 Gbit/s |

In reality, the way to the relay and from there to the server counts most: a relay 10 ms off the direct path adds these 10 ms. [relay-cost](../../tools/relay-cost/README.md) has all numbers and repeats the measurement.

Everything that players send and receive passes through the relay twice, once in and once out, so its connection needs room for that.

## How it works

**Two connections.** A tunnel consists of two QUIC connections, both opened by the node. One carries TCP and slows down when the network is full, as every download should. The other carries only the packets of the game and does not slow down after a loss, because a game sends as much as it needs and late packets are useless to it. With an ordinary connection, a line that loses 1% of the packets lost 79% of them.

**Keys.** The node accepts only the relay with the RelayID that the owner has entered. The relay asks the node for a signature of the server's key, bound to this one connection, so nobody else can get the ports of the server. The sign-in of players stays encrypted between player and node. The relay forwards it without being able to read it.

**No way back.** While no relay can be reached, the server is offline. The node checks before every signature that an announcement with a relay contains no address of its own, and it contacts Hubs only through the relay. [`hidden_address.py`](../../tools/experiments/README.md#hidden-address) captures all packets and confirms it.

**Addresses of players.** The game sees each player at an own address from `127.64.0.0/10`, so limits and bans by address do not hit all players at once. It does not see the real one. This works on Linux and Windows.

## Limits against abuse

| | |
|---|---|
| UDP goes only to addresses that have sent something first, and stops | after 3 minutes of silence |
| Packets from one player | 2000 a second |
| Players of one server over UDP | 4096, at most 64 from one address |
| TCP connections of one server | 900, at most 32 from one address |
| Servers with `--everybody` | 100 |

The relay connects to a Hub only after that Hub has proven its identity, so it cannot be used to reach other machines.

## Not there yet

- a limit of the bandwidth for each server;
- another way for the tunnel where UDP to the outside is blocked;
- a warning if the port of the game is open at the real address;
- a search for relays. The owner has to know the address of one.
