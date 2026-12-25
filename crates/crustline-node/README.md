# Crustline node

`crustd` runs beside a game server and announces it to several Hubs. It also signs players in. Each Hub is told independently, so one that is down does not affect the others. When the node stops, it withdraws the server from the catalogs.

> [!WARNING]
> This is an experiment. The name and the players come from the game, but sign-in is not connected to it yet: after signing in, a player only appears in a built-in test room.

```sh
crustd init --network 0011223344556677
crustd run --hub 'https://127.0.0.1:8443#<HubID>' --hub 'https://127.0.0.1:8444#<HubID>' \
  --name "My server" --game org.example.game --address 192.0.2.7:27015
```

`init` creates the identity and shows its recovery phrase once. The phrase is not stored. The file `server.identity` contains only a working key, so it has to be kept private but does not have to be backed up.

## open.mp and SA-MP

With `--query` the node asks the game server for its name, players and slots over the [query protocol](https://open.mp/docs/tutorials/QueryMechanism) of SA-MP, which open.mp also answers. Nothing has to be installed in the game server. Queries have to be allowed there, which is the default (`enable_query` in the `config.json` of open.mp).

```sh
crustd run --hub 'https://127.0.0.1:8443#<HubID>' \
  --query 127.0.0.1:7777 --game mp.open --address 192.0.2.7:7777
```

| What happens in the game | What the catalogs show |
|---|---|
| The name or the number of players changes | The change, after at most about a minute. The node announces at most once a minute, however many players come and go |
| No answer for a minute | The server is withdrawn |
| It answers again | The server is back, without a restart of the node |

- `--name` replaces the name that the game gives.
- `--query-encoding` is for names that are not UTF-8, for example `windows-1251` for Cyrillic letters. The protocol does not say which encoding a server uses.
- The query address has to be IPv4, like the protocol itself.
- The number of players is the word of the server. open.mp does not count its NPCs.

Without `--query`, the node announces the name from `--name` and no players.

## Sign-in

Players connect to the port given with `--listen` (TCP 7443 by default) over TLS 1.3 and HTTP/2. The certificate is self-signed and new after each start. It needs no authority, because the node signs a statement with its working key that the certificate is its own. The player then signs the same statement with a key that only this server sees, so a sign-in cannot be repeated or passed on to another server.

`--sign-in-address` sets the public address if it differs from the host of the game server.

## Another machine

To move the server to another machine, run `crustd restore` there and enter the phrase. The ServerID stays the same, and the key on the old machine stops working as soon as the Hubs hear of the new one.

The phrase does not bring back the players. The server knows them from `accounts.db`, so stop it and copy that file as well. Without it, players can sign in, but the server treats them as new.
