# Crustline node

`crustd` runs beside a game server and announces it to several Hubs. It also signs players in. Each Hub is told independently, so one that is down does not affect the others. When the node stops, it withdraws the server from the catalogs.

> [!WARNING]
> This is an experiment. It is not connected to a game yet: after signing in, a player only appears in a built-in test room.

```sh
crustd init --network 0011223344556677
crustd run --hub 'https://127.0.0.1:8443#<HubID>' --hub 'https://127.0.0.1:8444#<HubID>' \
  --name "My server" --game org.example.game --address 192.0.2.7:27015
```

`init` creates the identity and shows its recovery phrase once. The phrase is not stored. The file `server.identity` contains only a working key, so it has to be kept private but does not have to be backed up.

## Settings of an installed node

`crustd run --home DIRECTORY` reads everything from the directory of an [installed node](src/home.rs). The owner edits `config/crustd.toml`:

```toml
name = "My server"
game = "org.example.game"
address = "192.0.2.7:27015"
max_players = 50
visibility = "public"
hubs = ["https://192.0.2.1:8443#<HubID>"]

[hub]
enabled = false

[panel]
enabled = true
listen = "127.0.0.1:0"
```

`visibility` has no default, because an address that has been published stays known. A `private` server tells no Hub about itself.

With `enabled = true` under `[hub]`, the node also runs a Hub. It listens on TCP 8443, synchronizes with the Hubs in `hubs`, and carries the updates that the owner trusts. It needs its own identity in `keys/hub.identity`. If the Hub fails, the game server is not affected.

## Sign-in

Players connect to the port given with `--listen` (TCP 7443 by default) over TLS 1.3 and HTTP/2. The certificate is self-signed and new after each start. It needs no authority, because the node signs a statement with its working key that the certificate is its own. The player then signs the same statement with a key that only this server sees, so a sign-in cannot be repeated or passed on to another server.

`--sign-in-address` sets the public address if it differs from the host of the game server.

## Owner panel

The node serves a web page for the owner: which Hubs show the server, checks that explain problems, the players who have signed in, and bans.

```sh
crustd panel
```

prints a link to the panel of the running node. The link works once, within 5 minutes, and the page stays open for up to 12 hours. Run the command as the same user as the node and with the same `--identity`.

- **Only this machine.** The panel listens on a loopback address with a random port and refuses others. To open it from elsewhere, choose a port with `--panel 127.0.0.1:7480` and use an SSH tunnel: `ssh -L 7480:127.0.0.1:7480 your-server`.
- **No secrets.** The panel never shows or asks for the recovery phrase or a key.
- **Way in.** While the node runs, `server.panel` beside the identity lets `crustd panel` ask for links. Only the user of the node can read it. On Windows, the permissions of the directory decide.
- `--no-panel`, or `enabled = false` under `[panel]`, turns the panel off. `listen` there sets the address, like `--panel`.

On an installed node, the owner can change the name, game, addresses, visibility and Hubs in the panel. It writes them to `config/crustd.toml`, which removes comments from that file, and starts the node again. The game keeps running. The ports the node listens on can be changed only in the file, because a mistake there would close the panel too.

A ban applies to the key by which this server knows the player. It takes effect at the next sign-in and does not remove anybody from a running game yet. Someone who creates a new Crustline identity is a new player to the server.

## Another machine

To move the server to another machine, run `crustd restore` there and enter the phrase. The ServerID stays the same, and the key on the old machine stops working as soon as the Hubs hear of the new one.

The phrase does not bring back the players. The server knows them and their bans from `accounts.db`, so stop it and copy that file as well. Without it, players can sign in, but the server treats them as new.
