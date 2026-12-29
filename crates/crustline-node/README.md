# Crustline node

`crustd` runs beside a game server and announces it to several Hubs. It also signs players in. Each Hub is told independently, so one that is down does not affect the others. When the node stops, it withdraws the server from the catalogs.

> [!WARNING]
> This is an experiment. The interfaces can still change.

```sh
crustd init --network 0011223344556677
crustd run --hub 'https://127.0.0.1:8443#<HubID>' --hub 'https://127.0.0.1:8444#<HubID>' \
  --name "My server" --game org.example.game --address 192.0.2.7:27015
```

`init` creates the identity and shows its recovery phrase once. The phrase is not stored. The file `server.identity` contains only a working key, so it has to be kept private but does not have to be backed up.

## Finding Hubs

One Hub is enough to begin with. A public server should be shown by five, so the node asks the Hubs it knows for others and announces the server there too. The owner's choice comes first: Hubs named by the owner are never given up, and others are found only if there are fewer than five, or if some have failed for five minutes. A Hub that the node found is replaced after the same time.

- `--publish-to`, or `publish_to` in the settings, changes the number. With a number that is not larger than that of the named Hubs, the node looks for others only while some of those fail. With `--publish-to 0` it uses only the named ones.
- A Hub has to prove its identity first, and has to store servers of this game. Those in different networks are preferred.
- The node remembers Hubs in `--hub-list`, which is `data/hubs.txt` on an installed node.
- Found Hubs at local addresses are refused unless `--allow-network` permits them.
- Players who sign in can ask the node which Hubs show the server (`GET /crustline/v1/hubs`). They find the server through them after it has moved. A private server names none.

The owner panel marks the Hubs that the node found.

## Is the port open?

After each Hub has accepted the announcement, the node asks it to connect to the sign-in address from outside, where the server has to prove its key. The owner panel shows the result under *Public address* and says what to do if players cannot get in. The node also prints each new result. It asks again every five minutes, or every minute while something is wrong.

One Hub could be wrong, so it is a problem only if no Hub gets through. The port of the game itself is not checked, and neither is a private server, because no Hub knows it. [How a Hub checks](../crustline-hub/README.md#checking-whether-a-server-can-be-reached) is described there.

## Settings of an installed node

`crustd run --home DIRECTORY` reads everything from the directory of an [installed node](src/home.rs). The owner edits `config/crustd.toml`:

```toml
name = "My server"
game = "org.example.game"
address = "192.0.2.7:27015"
max_players = 50
visibility = "public"
hubs = ["https://192.0.2.1:8443#<HubID>"]
publish_to = 5  # how many Hubs should show the server

[about]
languages = ["en", "de"]  # launchers show them as flags, the main one first
mode = "Roleplay"         # how it is played, in up to 24 characters
summary = "A town by the sea"  # what awaits the player, in one line of up to 45 characters
picture = "picture.jpg"    # for lists of servers, see below

[hub]
enabled = false

[panel]
enabled = true
listen = "127.0.0.1:0"

[local_api]
listen = "127.0.0.1:7444"
```

`[update]` says [when updates are installed](../../docs/installation.md#updates).

All fields under `[about]` are optional. There can be up to eight languages. On the command line the fields are `--language`, which can be repeated, `--mode`, `--summary` and `--picture`. They are part of the announcement, so players see a change as soon as the node has restarted.

The picture is a PNG or JPEG file of up to 96 KiB, with up to 640 pixels on each side. A relative path starts at the directory of `crustd.toml`. The node gives the file to its Hubs, so players do not ask your machine for it. The announcement has the hash of the file, so nobody can exchange the picture. A photo may say where it was taken: remove such data first, because everybody gets the file as it is. If the file cannot be used, the node says why and goes on without a picture.

`visibility` has no default, because an address that has been published stays known. A `private` server tells no Hub about itself, and a `protected` one [hides behind relays](#protected-server).

With `enabled = true` under `[hub]`, the node also runs a Hub. It listens on TCP 8443, synchronizes with the Hubs in `hubs`, and carries the updates that the owner trusts. It needs its own identity in `keys/hub.identity`. If the Hub fails, the game server is not affected.

The Hub of a `public` server also [finds other Hubs](../crustline-hub/README.md#finding-other-hubs) and announces itself at the host of `address` with the port of `listen`. The Hub of a `private` server does neither. Two more settings are possible:

```toml
[hub]
enabled = true
public_address = "hub.example.org:8443" # if it differs from the address of the server
games = ["org.example.game"]            # store only servers of these games
```

### Your own join screen

While a player waits to come in, the program of the player can show your picture and texts instead of its own screen:

```toml
[join]
title = "Welcome to the bay"             # up to 40 characters
texts = ["The bank is by the harbour."]  # up to 8 tips or news of up to 160 characters each
picture = "join.jpg"                     # up to 240 KiB and 1920 pixels on each side
background = "#102030"                   # behind the picture
accent = "#ff8000"                       # for what stands out, such as the progress
```

All of it is optional. A server gives only a picture, texts and colours, never code or a layout. The program of the player always draws the step, the place in the queue, errors and the button to cancel. Without `[join]`, players see its usual screen.

### The certificate of your game server

Some games encrypt their own connection and accept only a server whose certificate they know. The node can hand it to players when they sign in, so you need not send anybody a file:

```toml
[game_certificate]
file = "cert.der"   # in DER, not PEM. A relative path starts at the directory of crustd.toml
name = "my-server"  # the name in the certificate
```

Give only the certificate, never its private key. The node reads the file again for each player, so a new certificate needs no restart.

### A door to a game server without Crustline

A game server does not have to know Crustline to have players who sign in with it. With this table, they enter the game through the node:

```toml
[door]
```

Install the node beside the game server, add the table, and open the port of the sign-in, 7443, for UDP as well as for TCP. Nothing changes in the game server. Its own port stays as it is, so people can still enter the way they did before, and the door is a second way in. The node leaves it to you whether you close the first one.

| Setting | Default |
|---|---|
| `listen` | The address and port of the sign-in, but UDP |
| `public_port` | The port of `listen`. For a router that forwards another one |
| `game` | `127.0.0.1` with the port of `address` |

- **Only after a sign-in.** The program of the player gets a key with the sign-in, and every packet is encrypted and signed with it. Somebody who listens on the way cannot use the visit, and neither can a neighbour with the same address.
- **Bans work at once.** The node ends the visit of a banned player immediately, without the help of the game. The game server then loses the connection and removes the player after its own timeout. The ban does not close the game server's own port.
- **Restarts do not matter.** The game does not notice when the node starts again, for example after an update. Visits end after five minutes without a sign of the player.
- **Players look different to the game.** Each has an own address from `127.64.0.0/10` there, the same one at each visit in nearly every case. So limits and bans by address concern one player and not all of them. If `game` is not an address that starts with `127.`, or on macOS, all players have the address of this machine.
- **Packets become 31 bytes longer** on their way through the internet, and are never split. Games that send packets of more than about 1440 bytes do not work.

> [!WARNING]
> **Some game servers trust connections from their own machine**, for example with a remote console, test commands or a check that they skip. Players at the door look like that. Turn such rights off, or do not use the door. The password of a remote console has to be as good as if its port were open to everybody.

In Docker, the container needs `--network host` to reach the game on the same machine. A [protected server](#protected-server) cannot have a door yet, because relays do not lead to it.

The program of the player calls [`crustline_client::door::open`](../crustline-client/src/door.rs) and gives the game the address that it returns. To try it by hand, use `crustline join --door`.

### Several servers as one project

An owner with several servers can show them as one project. One server leads it, and its settings have the name of the project and the ServerIDs of the others:

```toml
[project]
name = "My project"
languages = ["en", "de"]
summary = "Three towns, one story"
picture = "project.jpg"
servers = ["<ServerID>", "<ServerID>"]  # up to 199 others
```

Each of the others names the ServerID of the server that leads:

```toml
[project]
id = "<ServerID>"
```

A server counts as part of the project only if both sides say so, each with a signature of its own. So nobody can put their server into your project, or your server into theirs. All servers of a project have the same `game`. While the server that leads is away, the project stays together for up to 30 days. A server without `[project]` stands on its own.

## Protected server

Players and Hubs see the address of a [relay](../crustline-relay/README.md) instead of that of the server. Whoever runs the relay does learn it.

```sh
crustd run --hub 'https://192.0.2.1:8443#<HubID>' --name "My server" --game org.example.game \
  --address 127.0.0.1:27015 --relay '203.0.113.5:7445#<RelayID>'
```

On an installed node:

```toml
visibility = "protected"
address = "127.0.0.1:27015" # where this machine reaches the game, never published
relays = ["203.0.113.5:7445#<RelayID>"] # up to four, the preferred one first
```

- **No way back.** The node announces only addresses of relays. A relay that comes or goes is announced within a few seconds. If none can be reached, the server is offline until one is back. It never shows its own address instead.
- **Nothing is open.** The node listens for sign-ins only on this machine and opens the tunnels itself. Let the game listen on `127.0.0.1` as well, or close its port, because an open one can be found.
- **Only named Hubs.** The node reaches them through the relay. It does not look for others, and it runs no Hub of its own.
- **Updates by hand.** The updater would contact the Hubs directly, so it does not run by itself, not even for important updates. `crustline-setup update --reveal-address` updates once and shows your address to the Hubs.
- **Players look different to the game.** Each one has an own address from `127.64.0.0/10` there, not the real one.

A server that was public keeps its old address in the memory of others. Change the address before you protect it.

## open.mp and SA-MP

With `--query` the node asks the game server for its name, players and slots over the [query protocol](https://open.mp/docs/tutorials/QueryMechanism) of SA-MP, which open.mp also answers. Nothing has to be installed in the game server for this. The [component for open.mp](../../adapters/open-mp/README.md) adds sign-in and removes banned players. Queries have to be allowed there, which is the default (`enable_query` in the `config.json` of open.mp).

```sh
crustd run --hub 'https://127.0.0.1:8443#<HubID>' \
  --query 127.0.0.1:7777 --game mp.open --address 192.0.2.7:7777
```

An installed node has a table in `config/crustd.toml` for this. It takes the place of `name` and `max_players`:

```toml
[query]
address = "127.0.0.1:7777"
encoding = "windows-1251"  # only for a name that is not UTF-8
```

| What happens in the game | What the catalogs show |
|---|---|
| The name or the number of players changes | The change, after at most about a minute. The node announces at most once a minute, however many players come and go |
| No answer for a minute | The server is withdrawn |
| It answers again | The server is back, without a restart of the node |

- `--name`, or `name` in the file, replaces the name that the game gives.
- `--query-encoding`, or `encoding` in the file, is for names that are not UTF-8, for example `windows-1251` for Cyrillic letters. The protocol does not say which encoding a server uses.
- The query address has to be IPv4, like the protocol itself.
- The number of players is the word of the server. open.mp does not count its NPCs.

[ReVIvedMP](#revivedmp) and [VI:MP](../../adapters/vi-mp/README.md) answer with protocols of their own, which the node tries if the first question stays without an answer.

Tried with a server of open.mp 1.6.7 and players that a test component added. Not tried yet: players with a real game client, and a server of the original SA-MP.

Without a query, the node announces the name that the owner gives and no players.

## ReVIvedMP

A server of ReVIvedMP needs a [door](#a-door-to-a-game-server-without-crustline) for players of Crustline, and the query for its name and players. Nothing changes in the game server. In `config/crustd.toml` of an installed node:

```toml
game = "mp.revive"
address = "192.0.2.7:7777"

[query]
address = "127.0.0.1:7777"

[door]
```

A ban at the node closes the door at once, and the game removes the player about ten seconds later. **It does not hold at the port of the game itself**: scripts of ReVIvedMP learn no address of a player and cannot ask the node, and without an account a player there is only a name. For bans that hold everywhere, close that port with `bind = "127.0.0.1"` in `revived-server.toml`. Then only players of Crustline can enter.

With `require_account = true` the server accepts only players whom the launcher of ReVIvedMP has signed in.

Tried with the server 0.1.463 for Linux and its test client, not yet with the real game.

## Sign-in

Players connect to the port given with `--listen` (TCP 7443 by default) over TLS 1.3 and HTTP/2. The certificate is self-signed and new after each start. It needs no authority, because the node signs a statement with its working key that the certificate is its own. The player then signs the same statement with a key that only this server sees, so a sign-in cannot be repeated or passed on to another server.

`--sign-in-address` sets the public address if it differs from the host of the game server.

A player who has signed in gets a one-time token, which lets them into the game.

## Local API

The game server, or an adapter inside it, exchanges the tokens of players and hears of bans over HTTP on `127.0.0.1:7444`. Nothing listens there until the owner adds an adapter:

```sh
crustd adapter add my-game
```

The [documentation of the local API](../../docs/local-api.md) describes every request. For open.mp there is a [ready component](../../adapters/open-mp/README.md), for FasterMP a [ready script](../../adapters/fastermp/README.md), for AmericasM [another](../../adapters/americasm/README.md).

## Owner panel

The node serves a web page for the owner: the players online, which Hubs show the server, checks that explain problems, the players who have signed in, and bans.

```sh
crustd panel
```

prints a link to the panel of the running node. The link works once, within 5 minutes, and the page stays open for up to 12 hours. Run the command as the same user as the node and with the same `--identity`.

- **Only this machine.** The panel listens on a loopback address with a random port and refuses others. To open it from elsewhere, choose a port with `--panel 127.0.0.1:7480` and use an SSH tunnel: `ssh -L 7480:127.0.0.1:7480 your-server`.
- **No secrets.** The panel never shows or asks for the recovery phrase or a key.
- **Languages.** English and Russian. The panel starts in the first language of the browser that it knows, and the owner can choose another one in the top bar. The translations are in `src/panel/assets/languages.js`.
- **Way in.** While the node runs, `server.panel` beside the identity lets `crustd panel` ask for links. Only the user of the node can read it. On Windows, the permissions of the directory decide.
- **From another machine.** The owner can let [a panel that somebody else runs](../../docs/remote-panel.md) manage the server too. It is off by default.
- `--no-panel`, or `enabled = false` under `[panel]`, turns the panel off. `listen` there sets the address, like `--panel`.

On an installed node, the owner can change the name, game, query, addresses, visibility and Hubs in the panel. It writes them to `config/crustd.toml`, which removes comments from that file, and starts the node again. The game keeps running. The ports the node listens on can be changed only in the file, because a mistake there would close the panel too.

An installed node also shows new versions there, and the owner [chooses when regular ones are installed](../../docs/installation.md#updates). The panel cannot install them, because the node has no right to replace itself.

A ban applies to the key by which this server knows the player. It takes effect at the next sign-in. Somebody who is already playing is removed only if an adapter in the game, such as the one [for open.mp](../../adapters/open-mp/README.md), listens for bans over the local API. Someone who creates a new Crustline identity is a new player to the server.

## Another machine

To move the server to another machine, run `crustd restore` there and enter the phrase. The ServerID stays the same, and the key on the old machine stops working as soon as the Hubs hear of the new one.

The phrase does not bring back the players. The server knows them and their bans from `accounts.db`, so stop it and copy that file as well. Without it, players can sign in, but the server treats them as new.
