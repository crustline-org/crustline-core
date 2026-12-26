# Cost of a relay

Measures what players notice when a server hides behind a [relay](../../crates/crustline-relay/README.md): the same players reach the same game directly and through the relay.

**Answer.** Up to 500 players, the relay adds less than 1 ms in the median and loses nothing. On a line that loses packets, no more are lost than without it. What remains is the distance: players take the way over the relay.

```sh
cargo build --release -p crustline-relay -p crustline-relay-cost
target/release/crustline-relay-cost target/release/crustline-relay --seconds 5
```

This takes about two minutes. The game, the node and the relay run as separate processes. Each player sends 50 packets of 100 bytes a second and gets an answer of 500 bytes to each, which is a lot for most games. The tool measures the time until the answer arrives. A packet without an answer counts as lost.

## Results

Two runs on 25 December 2026 on a virtual machine with 4 cores (Intel Xeon, 2.6 GHz), which also ran the players. The table shows the second one. *Packets* counts both directions, and 100% CPU is one core.

### Within one machine

This is the pure cost of the programs, without any network.

| Load | Path | Packets/s | Lost | Median, ms | 99%, ms | 99.9%, ms | Relay CPU | Node CPU |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| 100 players | Direct | 10000 | 0.00% | 0.28 | 0.58 | 0.90 | | |
| 100 players | Relay | 10000 | 0.00% | 0.64 | 1.31 | 11.99 | 19% | 24% |
| 500 players | Direct | 50000 | 0.00% | 0.32 | 1.26 | 1.94 | | |
| 500 players | Relay | 50000 | 0.00% | 0.95 | 2.47 | 13.30 | 42% | 63% |
| 1000 players | Direct | 100000 | 0.00% | 0.38 | 4.10 | 5.15 | | |
| 1000 players | Relay | 100000 | 0.00% | 3.00 | 25.47 | 39.51 | 59% | 87% |
| 100 players, large packets | Direct | 10000 | 0.00% | 0.22 | 0.49 | 0.70 | | |
| 100 players, large packets | Relay | 10000 | 0.00% | 0.50 | 1.05 | 1.26 | 16% | 23% |

In the first run, the medians through the relay were 0.51, 0.79 and 2.41 ms with 100, 500 and 1000 players, and no packet was lost either.

With 1000 players the delay grows. The likely reason is that game, node, relay and players share four cores, but how much would remain with the players on other machines was not measured.

### Downloads

| Path | Mbit/s |
|---|---:|
| Direct | 13222 |
| Relay | 2660 |

Encryption takes this much. It matters only for connections faster than 2 Gbit/s.

### Over a long line

Between the node and the relay, or between the player and the game, a program delays every packet and loses some at random. The delay is there and back, and the loss is for each direction.

| Load | Path | Packets/s | Lost | Median, ms | 99%, ms | 99.9%, ms | Relay CPU | Node CPU |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| 20 ms, no loss | Direct | 10000 | 0.00% | 22.54 | 24.15 | 25.93 | | |
| 20 ms, no loss | Relay | 10000 | 0.00% | 22.57 | 24.50 | 27.24 | 17% | 27% |
| 20 ms, no loss, during a download | Relay | 10000 | 0.00% | 23.50 | 30.87 | 38.30 | 39% | 52% |
| 20 ms, 1% loss | Direct | 10000 | 2.03% | 22.57 | 24.18 | 24.47 | | |
| 20 ms, 1% loss | Relay | 10000 | 1.89% | 22.61 | 24.37 | 24.96 | 17% | 25% |
| 80 ms, 3% loss | Direct | 10000 | 5.68% | 82.51 | 84.18 | 90.38 | | |
| 80 ms, 3% loss | Relay | 10000 | 5.86% | 82.61 | 84.56 | 87.59 | 17% | 27% |

The download ran through the same tunnel at 1136 Mbit/s and made the game about 1 ms slower.

## Why the game has a connection of its own

An ordinary connection sends less after each lost packet, which is right for downloads and wrong for a game. To see how much this matters, the relay was changed to use one, with the 100 players from above:

| Line | Ordinary connection | Connection for the game |
|---|---:|---:|
| 20 ms, 1% loss | 78.54% lost, 837 ms | 1.89% lost, 23 ms |
| 80 ms, 3% loss | 98.78% lost, 4818 ms | 5.86% lost, 83 ms |

The test `a_bad_line_does_not_slow_down_the_game` keeps it that way.

## Limits of the measurement

- It ran on one machine. Between real servers it has not been repeated yet.
- The way of the player to the relay is not part of it. A relay adds as much delay as the detour takes.
- The line loses packets at random. Real networks often lose many at once.
- The rarest delays, 99.9%, differ much between runs, because all processes share four cores.
