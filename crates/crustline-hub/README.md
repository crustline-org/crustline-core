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

The second Hub reads the first one every 60 seconds. For both directions, give the first one a `--peer` as well, or let the Hubs [find each other](#finding-other-hubs). `--help` lists all options.

Beside the database, the Hub keeps a small file with the ending `.state`. It reveals that the database was lost, replaced with an older copy or not closed properly. Do not include it in backups of the database.

## Finding other Hubs

A Hub needs one `--peer` to begin with and finds more until it reads four Hubs, or as many as `--neighbours` says. With `--neighbours 0` it reads only those named with `--peer`.

With `--public-address 192.0.2.1:8443` a Hub announces itself, so that others find it as well. The announcement is a signed `hub.announce` record. The Hub gives it to its neighbours, and it spreads like any other record. It cannot be taken back from everybody who has seen it.

- **An address is only a claim.** A Hub connects to it, asks for a proof of identity, and only then remembers the Hub in its address book and tells others about it. After a restart, the address book is enough to find the network again.
- **Strangers cause little traffic.** A Hub tries at most eight addresses in one round and at most four unknown ones per hour in one network (IPv4 /24 or IPv6 /48). Addresses that fail are left alone for longer each time. Local addresses are refused unless `--allow-network` permits them.
- **Neighbours are diverse.** Of the Hubs that were found, at most one is in the same IPv4 /16 or IPv6 /32. A Hub for other games is not used, and at most half of them may lack some of the games that this Hub stores.
- **Old neighbours stay.** Only the newest one is replaced once an hour, so that new Hubs are read by somebody. A neighbour that fails five times in a row is replaced as well.

To try this on one machine, add `--allow-network 127.0.0.0/8` and a `--public-address` on `127.0.0.1` to each Hub.

## Checking whether a server can be reached

A node cannot see from its own machine whether a firewall keeps players out, so it asks its Hubs. The Hub takes the sign-in addresses from the valid announcement of the server, connects like a player, and lets the server prove its key. The answer says what happened, for example `reachable`, `timeout` or `other_server`. While the check runs, the answer is empty and the node asks again.

Anybody can announce any address, so the check is built to be useless against others:

- **Only public addresses.** Local ones are refused unless `--allow-network` permits them, and so are those of the Hub's own machine. A name is looked up once, and the Hub connects to the result.
- **Little traffic to strangers.** An address other than the one the request came from is tried once per minute, with at most 10 in one network (IPv4 /24 or IPv6 /48) and 300 in total. The answer then says only `reachable` or `unreachable`.
- **Only Crustline.** The Hub sends nothing but the beginning of a sign-in. Ports below 1024, except 443, and those of well-known services are not tried.

The result does not decide whether the Hub lists the server. A Hub behind another server that handles TLS does not know where requests come from, so it treats every address as a foreign one. The game's own port is not checked, because each game has its own protocol.

## A Hub for some games

With `--game org.example.game`, which can be repeated, a Hub stores only servers of these games and refuses others with the code `policy`. It still stores the identity records of all servers, so that it never hides from its neighbours that a key was replaced. The games can be changed at each start; the Hub then compares everything with its neighbours again.

Such a Hub asks its neighbours only for its own games, up to 50 of them. After it has lost its database, it reports the state `recovering` until it has read neighbours that together store all of its games.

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

The pictures below have a limit of their own, also about 1 GiB, and room is made in the same way.

## Pictures

Servers and projects can have a small picture for lists, and servers a larger one for the [join screen](../crustline-node/README.md#your-own-join-screen). Their records have only its hash. The node gives the file to its Hubs, and Hubs get missing files from their neighbours. Clients compare the file with the hash.

A Hub is not a place for any file. It keeps a picture only while a valid record names it, takes at most 8 for one identity, and accepts only PNG and JPEG files of up to 96 KiB with up to 640 pixels on each side, or up to 240 KiB and 1920 pixels for a join screen. It reads only the beginning of the file, so programs that draw it must treat it like anything else from a stranger.

The operator decides what the own Hub shows, also while it runs:

```sh
crustline-hub pictures --database hub.db list
crustline-hub pictures --database hub.db block <SHA-256 of the picture or ServerID>
crustline-hub pictures --database hub.db allow <SHA-256 of the picture or ServerID>
```

`block` hides one picture, or all pictures of a server, at once. The file is deleted within a minute and not taken again. The server stays in the list. Other Hubs are not told, because each operator decides alone.

## The list of approved servers

The owner of a launcher [signs a list](../../release/README.md#approved-servers) of the servers and pictures that players may see. A Hub carries it if its operator names the public key of the owner:

```sh
crustline-hub --approved-key <P-256 key as SEC1, 66 hexadecimal digits>
```

The option can be repeated. Anybody may bring a list, but only one that such a key has signed and that is newer than the present one is kept. Hubs with the option also get it from their neighbours. The pictures that it names stay whether a server names them or not, unless the operator has blocked them. A list has at most 256 KiB.

## Servers without a node

Most servers of a multiplayer run no node yet. A launcher can show them apart from the others, and for that a Hub reads the official lists of their multiplayers once a minute:

```sh
crustline-hub --outside app.fastermp=https://sixm-servers.vercel.app/api/servers \
  --outside app.vimp=https://masterlist.vimp.app/servers
```

Without the option, a Hub has nothing of this. `GET /crustline/v1/outside` gives the servers on which somebody plays: game, address, name, number of players and, for FasterMP, the fingerprint of the certificate. Names of players, pictures and descriptions are left out, and so are servers that need a password, that hide their address or that are in a local network. If a list does not answer, its last answer counts for ten minutes.

**Nothing in this list is signed or checked.** It is the word of the multiplayer and of the Hub, other Hubs do not copy it, and nobody signs in to these servers. A launcher must take it only from Hubs that its owner has named with their HubIDs. Each server has a number, the SHA-256 of `opentrack outside server v1`, its game and its address, with a line break between them. It takes the place of a ServerID, so the owner of a launcher can [refuse](../crustline-desk/README.md) such a server as any other.

## Interface

All bodies are CBOR in the profile of [CRUST-1](../../docs/spec/crust-1-records.md), except the files of pictures, signed updates, the approved list and the [servers without a node](#servers-without-a-node).

| Request | Purpose |
|---|---|
| `POST /crustline/v1/hello` | Proof of the identity of the Hub |
| `GET /crustline/v1/info` | Network, time, limits, state and games |
| `POST /crustline/v1/records` | Publish up to 64 records |
| `GET /crustline/v1/records/{type}/{subject}` | Records of one subject |
| `POST /crustline/v1/reach` | Whether this Hub can [reach a server](#checking-whether-a-server-can-be-reached) |
| `GET /crustline/v1/id/{id}` | Identity records of one subject |
| `GET /crustline/v1/servers?game=&after=` | Servers with a valid announcement, and what is needed to verify them |
| `GET /crustline/v1/projects?game=&after=` | Records of [projects](../crustline-node/README.md#several-servers-as-one-project), in the same form |
| `POST /crustline/v1/pictures/wanted` | Which of up to 64 pictures, given by their hashes, the Hub lacks and would keep |
| `POST /crustline/v1/pictures` | Give the Hub a picture, as a byte string |
| `GET /crustline/v1/pictures/{hash}` | A picture, as the file itself |
| `GET /crustline/v1/approved` | [The list of approved servers](#the-list-of-approved-servers), as the file itself |
| `POST /crustline/v1/approved` | Give the Hub a newer list, as a byte string |
| `GET /crustline/v1/outside` | [Servers without a node](#servers-without-a-node), as JSON |
| `GET /crustline/v1/hubs` | Up to 16 other Hubs that proved their identity within a day, and what is needed to verify their announcements |
| `GET /crustline/v1/sync/log?since=&games=` | Changes after a position |
| `GET /crustline/v1/sync/heads?after=&games=` | Headers of everything |
| `POST /crustline/v1/sync/fetch` | Records by hash |
| `/crustline/v1/mirror/{repo_id}/…` | [Signed updates](../crust-mirror/README.md#interface) |

The rules of synchronization are in the [architecture plan](../../docs/plan/04-synchronization.md#48-synchronization-mechanisms), and [measurements](../../tools/sync-cost/README.md) show what it costs.
