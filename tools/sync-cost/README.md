# Synchronization cost

Measures the traffic and the delay of [synchronization](../../docs/plan/04-synchronization.md#48-synchronization-mechanisms) between real Hubs with 10,000 servers. This is the second half of check K-6 of the [roadmap](../../docs/plan/15-roadmap.md). The first half is the [model](../../model/README.md) of the rules.

**Answer to K-6.** Hubs do not need to compare announcements regularly. With the change log alone, all Hubs converged after a break and after a crash, nothing was lost, and records arrived as fast as with regular comparisons. The comparisons added about 30% traffic and made the slowest records later.

```sh
cargo build --release --workspace

# Two methods side by side, about 35 minutes in real time.
target/release/crustline-sync-cost target/release/crustline-hub methods

# The same in 40 seconds with 600 servers. Shows only whether the Hubs converge.
target/release/crustline-sync-cost target/release/crustline-hub methods --quick

# What single events cost, about 20 seconds.
target/release/crustline-sync-cost target/release/crustline-hub
```

The Hubs run as separate processes and read each other through proxies that count bytes. The proxies can also delay the bytes and break the connection. The tool fails if records are lost or if the Hubs end up with different records.

## Two methods

The plan drops the regular comparison of server announcements on the condition that K-6 finds no harm in it. The tool therefore runs two sets of Hubs at the same time and publishes the same records to both:

| Method | How announcements travel |
|---|---|
| Log only | Through the change log. All headers are compared only after a cursor reset |
| Log and comparison | The same, and every link also compares all headers every 10 minutes |

Each set is a chain of three Hubs, A - B - C, in which neighbours read each other every 60 seconds. Every link has a round trip of 100 ms. Each server publishes to one Hub and renews its announcement every 5 minutes, as in the plan.

| Minutes | What happens |
|---|---|
| 0 to 5 | All servers announce themselves for the first time |
| 5 to 15 | Steady state |
| 15 to 25 | The connection between B and C is broken. Servers keep publishing on both sides |
| 22 | Published to C only: 100 servers of A move to C with a new key delegation, 100 servers of C withdraw their announcement, and 100 servers of A sign two different announcements for one moment, followed by a newer one that all Hubs get |
| 25 to 28 | The connection is back. Then the tool checks that every Hub has the proof of all 100 contradictions |
| 28 to 30 | C is killed and stays down. Its servers publish to B |
| 30 to 33 | C is back |
| 33 to 36 | Nothing is published. Then the tool compares the Hubs with each other and with what was published |

### Results

One run on 2026-12-25 on one Linux machine with 4 processors. 76,180 records were published to each set of Hubs. The Hubs were built from commit `abf94c5`, before storage scopes were added. The quick variant was repeated with scopes in place and found no losses either.

| Steady state | Log only | Log and comparison |
|---|---:|---:|
| Traffic per link and minute | 727 kB | 943 kB |
| Delay to a neighbour, median | 27.8 s | 28.5 s |
| Delay to a neighbour, 95% | 52.7 s | 55.6 s |
| Delay to a neighbour, longest | 56.8 s | 75.4 s |
| Delay over two links, median | 58.2 s | 57.9 s |
| Delay over two links, 95% | 91.3 s | 94.2 s |
| Delay over two links, longest | 97.4 s | 113.1 s |

| After an interruption | Log only | Log and comparison |
|---|---:|---:|
| Everything missed has arrived, after a break of 10 minutes | 72.0 s | 73.8 s |
| Everything missed has arrived, after a crash and 2 minutes of absence | 60.9 s | 61.1 s |
| Traffic between B and C in the 3 minutes after the break | 10.33 MB | 12.98 MB |
| Traffic between B and C in the 3 minutes after the crash | 12.25 MB | 14.53 MB |

| Property ([4.9](../../docs/plan/04-synchronization.md#49-convergence-and-acceptable-divergence)) | Log only | Log and comparison |
|---|---|---|
| All three Hubs hold the same records at the end | yes | yes |
| Every current record arrived, including withdrawals and new delegations | yes | yes |
| Every Hub has the proof of all contradictions 3 minutes after the break | yes | yes |
| Times a Hub went back to an older version | 0 | 0 |

### What follows

- **The regular comparison found nothing to repair.** Its only effects were more traffic and, while a comparison was running, a later reading of the log. One comparison takes about 200 requests one after another, which is some 20 seconds on this link.
- **The delay is mostly the wait for the next reading.** Half of the 60 seconds between two readings is the median for each link.
- **A crash still causes full comparisons, as the plan demands.** The returning Hub compares itself with its neighbour. The neighbour then compares itself twice, because the Hub starts a new log when it starts and another one when it has recovered.


### Does the tool notice errors?

It was tried with two Hubs that were broken on purpose, in the quick variant. Both were rejected:

| Broken rule | Found |
|---|---|
| Evidence of a contradiction is not requested if a newer version is known | All contradictions missing in A and B, with both methods. A regular comparison does not repair this |
| The log leaves out one announcement in 97 | Lost records with both methods. The regular comparison repaired most of them, but not those lost after the last comparison |

## Single events between two Hubs

One run on 2026-12-25, both Hubs on one Linux machine. The records take 8.96 MB: 10,000 inceptions, 10,000 delegations and 10,000 announcements with a body of about 250 bytes. Bytes include HTTP but not TCP, and there is no compression and no TLS.

| Event | Time | Received | Sent |
|---|---|---|---|
| First comparison, everything is missing | 3.3 s | 11.32 MB | 752 kB |
| Ten readings without changes | 10.0 s | 1470 B | 1220 B |
| One minute of new announcements, with publishing | 0.8 s | 1.14 MB | 76 kB |
| List of all headers, nothing is missing | 0.1 s | 2.23 MB | 18 kB |
| Return after a crash, a minute missed | 0.6 s | 3.13 MB | 92 kB |

One minute of announcements means 2,000 of them, because each server renews its announcement every 5 minutes and the plan reads the log every 60 seconds.

### What follows

- **The Hubs converge without a regular comparison of announcements,** also after the second Hub was stopped without warning and missed changes.
- **Constant traffic is about 1.2 MB per minute for each neighbour that is read,** or 150 kbit/s, if every announcement comes from that neighbour. Announcements that are already known cost only their header.
- **A regular comparison would be cheap as well.** Reading the list of all headers every 10 minutes adds about 2 MB to about 12 MB. It is unnecessary rather than too expensive.

## Two machines

`network` measures two Hubs on different machines over a real network and with TLS. One Hub, the simulated servers and the observer run on the first machine. 2,000 servers renew their announcements every 5 minutes for 26 minutes, half of them at each Hub. The second Hub is killed after 14 minutes and comes back 5 minutes later. Meanwhile its servers publish to the first one.

The tool prints the delays in both directions, the traffic of one direction, and how long the second Hub needs to catch up. It fails if a record is lost or if the Hubs end up with different records. All times come from the clock of the first machine.

Both machines need Linux with systemd and an open TCP port 7443. Build static programs, copy them and [`run.sh`](network/run.sh) into one directory on each machine, and start both sides as root within 10 minutes, the second machine first:

```sh
rustup target add x86_64-unknown-linux-musl
cargo build --release --locked --target x86_64-unknown-linux-musl \
  --package crustline-hub --package crustline-sync-cost

./run.sh there <address of the first machine>   # on the second machine
./run.sh here <address of the second machine>   # on the first machine
```

Each side runs in the background as the user `crustline`, or as the one in `LOAD_USER`, who must exist. It has low priority and at most half a processor core, 512 MB of memory and files of 1 GiB. The script reads the limits back from systemd and starts nothing if one is missing. It writes `work/log` and ends by itself after 45 minutes at the latest. `./run.sh stop` ends it at once, and `./run.sh clean` removes the unit and its files, the log included.

`crustline-sync-cost <crustline-hub> network 0.0.0.0:17443 127.0.0.1:17444 --quick` tries the same in half a minute with 200 servers. It needs another Hub at that address, which uses the network `73796e632d6b3600`, names the first Hub with `--peer` and synchronizes every second.

### Result

One run on 2026-12-26 between a server in Amsterdam (4 cores, CentOS 7) and one in Brazil (16 cores, Debian 12), with a round trip of 183 ms:

| Measurement | Result |
|---|---|
| Published and lost records | 14,400 and none |
| Longest delay in steady state, to the second Hub | 60.2 s |
| Longest delay in steady state, from the second Hub | 63.0 s |
| Traffic of one direction, with TLS | 175 kB per minute |
| Absence of the second Hub | 309.3 s |
| Until it had caught up | 20.2 s |
| Highest memory of one side, of 512 MB allowed | 21 MB |
| Processor time on the second machine, in 28 minutes | 10.2 s |

**Distance does not add much to the interval of 60 seconds** between two readings of a neighbour, which is most of the longest delay.

This run gives no median. The tool counted the 4,000 identity records, which it publishes all at once at the start, and this shifted the median to 48 s. The longest delays include those records, so no announcement took longer. The tool now waits until both Hubs have the identities. It has not run between two machines since then.

## Limits of the measurements

- The comparison lists all headers. The plan would compare digests of buckets first. That saves little for announcements, because a fifth of them changes every minute.
- The break and the crash happened once, with three Hubs and clocks that agree. Random histories with wrong clocks and lost writes are covered by the [model](../../model/README.md).
- The measurements on one machine are without TLS.
- The measurements of single events do not include a network delay. Requests follow one after another, so the distance matters: a minute of announcements takes about 60 round trips, which is 6 seconds at 100 ms each. The first comparison takes about 600 round trips, or a minute.
- The digests that the plan describes for long-lived records are not implemented. The Hub reads the full list of headers instead, but only when the log cannot be continued.
- The Hubs were killed as processes. A power failure can also lose data that the operating system has not written yet.
