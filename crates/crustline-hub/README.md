# Crustline Hub

Accepts signed records, stores them in SQLite, serves them over HTTP and synchronizes with other Hubs. A Hub is an untrusted cache: clients verify every record themselves.

> [!WARNING]
> This is an experiment. It speaks HTTP without TLS and has no limits per sender, so do not expose it to the internet. The message formats will change.

## Two Hubs on one machine

```sh
cargo build --release -p crustline-hub
target/release/crustline-hub --network 0011223344556677 --database a.db --listen 127.0.0.1:8080
target/release/crustline-hub --network 0011223344556677 --database b.db --listen 127.0.0.1:8081 --peer http://127.0.0.1:8080
```

The second Hub reads the first one every 60 seconds. For both directions, give the first one a `--peer` as well. `--help` lists all options.

Beside the database, the Hub keeps a small file with the ending `.state`. It reveals that the database was lost, replaced with an older copy or not closed properly. Do not include it in backups of the database.

## Signed updates

With `--mirror 1.root.json=REPO_ID` a Hub also carries the signed updates of that repository. Anyone may offer a release, and Hubs named with `--peer` pass them on. See [`crust-mirror`](../crust-mirror/README.md).

## Interface

All bodies are CBOR in the profile of [CRUST-1](../../docs/spec/crust-1-records.md), except the files of signed updates.

| Request | Purpose |
|---|---|
| `GET /crustline/v1/info` | Network, time, limits and state |
| `POST /crustline/v1/records` | Publish up to 64 records |
| `GET /crustline/v1/records/{type}/{subject}` | Records of one subject |
| `GET /crustline/v1/id/{id}` | Identity records of one subject |
| `GET /crustline/v1/servers?game=&after=` | Servers with a valid announcement, and what is needed to verify them |
| `GET /crustline/v1/sync/log?since=` | Changes after a position |
| `GET /crustline/v1/sync/heads?after=` | Headers of everything |
| `POST /crustline/v1/sync/fetch` | Records by hash |
| `/crustline/v1/mirror/{repo_id}/…` | [Signed updates](../crust-mirror/README.md#interface) |

The rules of synchronization are in the [architecture plan](../../docs/plan/04-synchronization.md#48-synchronization-mechanisms), and [measurements](../../tools/sync-cost/README.md) show what it costs.
