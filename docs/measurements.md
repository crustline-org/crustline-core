# Measurements

The numbers in the [README](../README.md) come from here. Each one names its conditions, because a number without them proves little.

> [!NOTE]
> The network measurements were each made once, with test keys. They show that something works and roughly how fast. They are not averages.

## The first network, 25 December 2026

| | |
|---|---|
| **Hub A** | Amsterdam, CentOS 7, 4 cores. Also ran the first game server |
| **Hub B** | Brazil, Debian 12, at another provider |
| **Player** | A laptop, through a commercial VPN |
| **Operator** | One person for both Hubs, so this does not yet prove that strangers can run the network together |
| **Error** | 1 to 2 seconds for times measured by asking repeatedly |

### Announce, sign in, move

| What was done | Result | Time |
|---|---|---|
| A server is announced to both Hubs | Listed by both | A 0.8 s, B 3.1 s |
| A player signs in | Signed in | 292 ms |
| With both Hubs off, the server moves from A to B with the recovery phrase alone | Same ServerID | not measured |
| A player who knows only the old address looks for it | Signed in at the second attempt | 3.8 s after the start on B |
| A server is announced only to A | Listed by B | 28.7 s and 45.3 s, with synchronization every 60 s |

The first attempt after the move failed, because the key changed while the client was reading. This has been [fixed](https://github.com/crustline-org/crustline-core/pull/27), with a test that repeats it. The move was not measured again.

Each program used 7 to 14 MB of memory.

### Without the first Hub

Hub A was switched off on 25 December at 16:26:34 UTC and stayed off for a little over 24 hours, until 16:32:33 UTC the next day. These checks were made in the first minute:

| Start (UTC) | What was done with Hub B alone | Result | Time |
|---|---|---|---|
| 16:26:40 | A player asks for the server list | Listed | 1.7 s |
| 16:26:42 | A known player joins at the saved address, without any Hub | Signed in | 0.93 s |
| 16:26:43 | A new release is offered to B and installed | Installed | 8.2 s and 13.2 s |
| 16:27:19 | A new server is announced | Listed | 2.7 s |
| 16:27:23 | A new player joins the new server | Signed in | 1.69 s |

After 24 hours, before Hub A came back:

| What was done with Hub B alone | Result | Time |
|---|---|---|
| A player asks for the server list | Both running servers are listed. A third one, stopped the day before, has left the list | not measured |
| A known player joins at the saved address, without any Hub | Signed in | 1.10 s |
| A player joins the server that was announced without Hub A | Signed in | 0.13 s |
| The updater asks for releases | Both releases are offered | not measured |

Hub B and both servers ran the whole time without a restart. They used 8 to 15 MB of memory each, and it did not grow. The data on B grew from 26 to 30 MB.

Then Hub A was started again:

| What Hub A had caught up with | Time after its start |
|---|---|
| The same servers as Hub B | 2.8 s |
| The release published while it was off | 5.5 s |
| The file of that release | 7.7 s |

Two flaws were found:

- A server wrote the same error every 15 seconds while the Hub was away, 5763 lines in a day. This has been [fixed](https://github.com/crustline-org/crustline-core/commit/d5030dc).
- A Hub that is catching up offers a release about 2 seconds before it has the file.

### Updates

| What was done | Result |
|---|---|
| A release with one of two required signatures | Refused when it was made |
| A file with one changed byte is offered to B | Refused by B, nothing installed, 10.0 s |
| A correct release is offered to B and installed from there | Installed, 10.4 s and 7.3 s |

## On one machine

| What | Result | Repeat it |
|---|---|---|
| The whole network as separate processes: two Hubs, then one, moves, a restored backup, no Hub at all | Every step passes in about 6 seconds | [Rehearsal](../tools/experiments/README.md#rehearsal) |
| A ban in the owner panel removes a player from a running open.mp 1.6.7 server | 25 ms on Linux and 343 ms on Windows, in [one run](https://github.com/crustline-org/crustline-core/actions/runs/51836287905) of the automatic checks. The players are programs that speak the network protocol of the game | [check.py](../adapters/open-mp/tests/check.py) |
| 500 players through a relay, 50,000 packets a second | None lost, 0.6 ms added in the median. A line that loses packets loses no more of them with a relay | [relay-cost](../tools/relay-cost/README.md) |
| Three Hubs, 10,000 servers, 76,180 records, a 10-minute break and a crash | Nothing lost, 727 kB per link and minute | [sync-cost](../tools/sync-cost/README.md) |
