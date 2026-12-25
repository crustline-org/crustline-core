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
```

`visibility` has no default, because an address that has been published stays known. A `private` server tells no Hub about itself.

With `enabled = true` under `[hub]`, the node also runs a Hub. It listens on TCP 8443, synchronizes with the Hubs in `hubs`, and carries the updates that the owner trusts. It needs its own identity in `keys/hub.identity`. If the Hub fails, the game server is not affected.

## Sign-in

Players connect to the port given with `--listen` (TCP 7443 by default) over TLS 1.3 and HTTP/2. The certificate is self-signed and new after each start. It needs no authority, because the node signs a statement with its working key that the certificate is its own. The player then signs the same statement with a key that only this server sees, so a sign-in cannot be repeated or passed on to another server.

`--sign-in-address` sets the public address if it differs from the host of the game server.

## Another machine

To move the server to another machine, run `crustd restore` there and enter the phrase. The ServerID stays the same, and the key on the old machine stops working as soon as the Hubs hear of the new one.

The phrase does not bring back the players. The server knows them from `accounts.db`, so stop it and copy that file as well. Without it, players can sign in, but the server treats them as new.
