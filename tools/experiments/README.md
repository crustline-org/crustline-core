# Experiments

The proof of concept has to pass ten experiments, E1 to E10 of the [roadmap](../../docs/plan/15-roadmap.md#150-early-proof-of-concept). This directory contains a rehearsal on one machine and the instructions for real servers.

## Rehearsal

```sh
cargo build --workspace
python3 tools/experiments/rehearse.py target/debug
```

Five Hubs, six game servers and three players run as separate processes, each with its own directory. The rehearsal needs Python 3.10 and nothing else, and takes a few seconds.

| Experiment | What the rehearsal does |
|---|---|
| E1, E2 | A server publishes to two Hubs, and a player finds it through each of them |
| E3 | The player signs in |
| E4 | The server moves to a new machine with the recovery phrase alone while all Hubs are off |
| E5 | The player finds the server at its new address. The time is measured |
| E6 | A server published at one Hub appears at the other, also after that Hub was restored from an old copy |
| E9 | The first Hub is switched off for good |
| E10 | The saved address works without any Hub. A new server and a new player need only the remaining Hub |
| V2 | Not one of the experiments: two Hubs that know only a third one find each other and go on without it. One of them stores a single game and loses its database. A game server and a player that know one Hub find the other one as well |

Two parts are checked elsewhere: changed records and repeated sign-ins in the tests of [`crustline-node`](../../crates/crustline-node/tests), and signed updates (E7, E8) in the tests of the [release tool](../../release/tests/test_updater.py).

The rehearsal shows that the programs work together. It does not replace the experiments, which are about independent operators and a real network.

## Hidden address

```sh
cargo build --workspace
sudo python3 tools/experiments/hidden_address.py target/debug
```

Checks that nobody learns the address of a server behind a [relay](../../crates/crustline-relay/README.md). It needs Linux, root, `iproute2` and `tcpdump`, and takes about a minute.

Network namespaces take the place of three machines: the server, one with two relays, and the public side with a Hub and a player. The server could reach the public side directly, so an attempt would not fail unnoticed. All packets are captured on both sides.

| Step | What has to happen |
|---|---|
| Two relays | The Hub lists the server, a player signs in, and the game answers |
| The first relay is killed | The player joins through the second |
| The second is killed as well | Nobody can join, and the node stays silent towards the Hub. With a relay back, players join again |
| Everything is searched | The server has sent packets only to the tunnel ports of the relays. No packet on the public side and no file of the Hub or the player contains its address |
| Somebody knows the address | The ports of the node and the game there are closed |
| The same server without a relay | The search finds the address, so it would have noticed a leak |

## On real servers

**Machines.** Two servers for Hubs, run by two different people at two different providers, and a third machine for the game server. A small virtual server is enough for each: 1 processor core, 1 GB of memory, 10 GB of disk, a current 64-bit Linux and a public IPv4 address. No domain names and no certificates are needed. The player can be any computer at home.

**Open ports.** TCP 8443 on both Hubs, TCP 7443 on the game server.

**Build.** On a 64-bit Linux machine with Rust and a C compiler for musl (`musl-tools` on Debian and Ubuntu). The programs contain all their libraries, so they do not depend on the distribution of the servers:

```sh
rustup target add x86_64-unknown-linux-musl
cargo build --release --locked --target x86_64-unknown-linux-musl \
  --package crustline-hub --package crustline-node --package crustline-client
```

**Hubs.** Each operator creates an identity and tells the other one the address with the HubID, but nothing secret. All participants use the same network identifier.

```sh
crustline-hub init --network 0011223344556677
crustline-hub --listen 0.0.0.0:8443 --peer 'https://<address of the other Hub>:8443#<its HubID>'
```

**Game server.** Write down the phrase that `init` shows. E4 needs it.

```sh
crustd init --network 0011223344556677
crustd run --hub 'https://<Hub A>:8443#<HubID>' --hub 'https://<Hub B>:8443#<HubID>' \
  --name "Test" --game org.example.game --address <public address>:27015
```

The node also announces the server to other Hubs that it finds. To measure how a record spreads from one Hub to another (E6), add `--publish-to 1` and name only one.

**Player.** To ask only the named Hubs, add `--ask 1`.

```sh
crustline create-player --network 0011223344556677
crustline join --hub 'https://<Hub A>:8443#<HubID>' --hub 'https://<Hub B>:8443#<HubID>' <ServerID>
```

**Updates (E7, E8 and the installation in E10).** Make a repository and two releases with [`crust-release`](../../release/README.md). Both Hubs carry it, so add `--mirror 1.root.json=<RepoID>` to their commands. Offer the first release to Hub B and install it from Hub B alone. Offer the second one for E10, after Hub A is off.

```sh
crust-offer --repo <repository> --network 0011223344556677 --hub 'https://<Hub B>:8443#<HubID>'
crust-updater --root /opt/crustline init --trusted-root 1.root.json --repo-id <RepoID>
crust-updater --root /opt/crustline install --network 0011223344556677 \
  --hub 'https://<Hub B>:8443#<HubID>'
```

These two programs are built like the others, with `--package crust-mirror --package crust-updater`.

Then follow the table above. After Hub A is switched off for E9, the network has to work for at least 24 hours.

**What to write down.** For each experiment the date, the machines and providers, the output of the commands, and these times: until a server appears at the second Hub, and until the player is connected after the address has changed. Also how far the clocks of the machines are apart.
