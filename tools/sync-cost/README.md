# Synchronization cost

Measures the traffic and the delay of [synchronization](../../docs/plan/04-synchronization.md#48-synchronization-mechanisms) between two Hubs with 10,000 servers. This is the second half of check K-6 of the [roadmap](../../docs/plan/15-roadmap.md).

```sh
cargo build --release --workspace
target/release/crustline-sync-cost target/release/crustline-hub
```

The tool starts two Hubs as separate processes. The second one reads the first one every second through a proxy that counts bytes. At the end, the tool compares the headers of all records in both Hubs and fails if they differ.

## Results

One run on 2026-12-25, both Hubs on one Linux machine. The records take 8.80 MB: 10,000 inceptions, 10,000 delegations and 10,000 announcements with a body of about 250 bytes. Bytes include HTTP but not TCP, and there is no compression and no TLS.

| Event | Time | Received | Sent |
|---|---|---|---|
| First comparison, everything is missing | 3.1 s | 11.00 MB | 752 kB |
| Ten readings without changes | 10.0 s | 1470 B | 1200 B |
| One minute of new announcements, with publishing | 0.7 s | 1.08 MB | 76 kB |
| List of all headers, nothing is missing | 0.1 s | 2.07 MB | 18 kB |
| Return after a crash, a minute missed | 0.4 s | 2.94 MB | 92 kB |

One minute of announcements means 2,000 of them, because each server renews its announcement every 5 minutes and the plan reads the log every 60 seconds.

## What follows

- **The Hubs converge without a regular comparison of announcements,** also after the second Hub was stopped without warning and missed changes.
- **Constant traffic is about 1.2 MB per minute for each neighbour that is read,** or 150 kbit/s, if every announcement comes from that neighbour. Announcements that are already known cost only their header.
- **A regular comparison would be cheap as well.** Reading the list of all headers every 10 minutes adds about 2 MB to about 12 MB. It is unnecessary rather than too expensive.

## Limits of the measurement

- The delay does not include a real network. Requests follow one after another, so the distance matters: a minute of announcements takes about 52 round trips, which is 5 seconds at 100 ms each. The first comparison takes about 510 round trips, or 51 seconds.
- The digests that the plan describes for long-lived records are not implemented. The Hub reads the full list of headers instead, but only when the log cannot be continued.
- The second Hub was killed as a process. A power failure can also lose data that the operating system has not written yet.
