# Crustline Hub

Accepts signed records, stores them in SQLite, serves them over HTTP and synchronizes with other Hubs. A Hub is an untrusted cache: clients verify every record themselves.

> [!WARNING]
> This is an experiment. There are no quotas for storage yet, so do not leave it open to the internet for long. The message formats will change.

## Two Hubs on one machine

```sh
cargo build --release -p crustline-hub
alias hub=target/release/crustline-hub
hub init --network 0011223344556677 --identity a.identity
hub init --network 0011223344556677 --identity b.identity
hub --identity a.identity --database a.db --listen 127.0.0.1:8443
hub --identity b.identity --database b.db --listen 127.0.0.1:8444 --peer 'https://127.0.0.1:8443#<HubID of a>'
```

`init` shows the recovery phrase of the Hub once. A Hub prints its full address with the HubID when it starts.

The second Hub reads the first one every 60 seconds. For both directions, give the first one a `--peer` as well. `--help` lists all options.

Beside the database, the Hub keeps a small file with the ending `.state`. It reveals that the database was lost, replaced with an older copy or not closed properly. Do not include it in backups of the database.

## A Hub for some games

With `--game org.example.game`, which can be repeated, a Hub stores only servers of these games and refuses others with the code `policy`. It still stores the identity records of all servers, so that it never hides from its neighbours that a key was replaced. The games can be changed at each start; the Hub then compares everything with its neighbours again.

## Encryption

Hubs serve HTTPS (TLS 1.3) with a self-signed certificate that is new after each start. No certificate authority is involved. Before anybody sends a request, the Hub signs a random number together with the key of its certificate, and the other side compares the identity with the HubID in the address. An address without a HubID accepts whoever answers. Records are still verified, but an impostor could leave some out.

With `--plain-http`, a Hub serves HTTP on a loopback address, for a server on the same machine that handles TLS.

## Signed updates

With `--mirror 1.root.json=REPO_ID` a Hub also carries the signed updates of that repository. Anyone may offer a release, and Hubs named with `--peer` pass them on. See [`crust-mirror`](../crust-mirror/README.md).

## Limits

Each sender, which is one IPv4 address or one IPv6 /64 network, may have 32 connections and make 1000 requests at once and 50 per second in the long run. A request with a large body counts as several. After that the Hub answers 429 with `rate_limited`, and other Hubs and clients wait before they continue. Addresses are kept in memory only, and only while they matter for these limits.

When all 1024 connections are in use, a new one takes the place of the oldest one from the network that has the most. A network is 256 neighbouring IPv4 addresses or an IPv6 /48.

With `--plain-http` there are no such limits, because the server in front hides the addresses. It has to set its own.

An identity can have 1000 records at a time. The database grows to about 1 GiB. After that, the Hub forgets the identities that it has known for the shortest time, with their records. A flood of new identities therefore cannot fill the disk or push out servers that were there before, but new servers may have to wait until it is over.

## Interface

All bodies are CBOR in the profile of [CRUST-1](../../docs/spec/crust-1-records.md), except the files of signed updates.

| Request | Purpose |
|---|---|
| `POST /crustline/v1/hello` | Proof of the identity of the Hub |
| `GET /crustline/v1/info` | Network, time, limits, state and games |
| `POST /crustline/v1/records` | Publish up to 64 records |
| `GET /crustline/v1/records/{type}/{subject}` | Records of one subject |
| `GET /crustline/v1/id/{id}` | Identity records of one subject |
| `GET /crustline/v1/servers?game=&after=` | Servers with a valid announcement, and what is needed to verify them |
| `GET /crustline/v1/sync/log?since=` | Changes after a position |
| `GET /crustline/v1/sync/heads?after=` | Headers of everything |
| `POST /crustline/v1/sync/fetch` | Records by hash |
| `/crustline/v1/mirror/{repo_id}/…` | [Signed updates](../crust-mirror/README.md#interface) |

The rules of synchronization are in the [architecture plan](../../docs/plan/04-synchronization.md#48-synchronization-mechanisms), and [measurements](../../tools/sync-cost/README.md) show what it costs.
