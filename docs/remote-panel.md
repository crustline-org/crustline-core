# A panel on another machine

The [owner panel](../crates/crustline-node/README.md#owner-panel) of a node opens only on its own machine. An owner who does not want that can let a panel that somebody else runs manage the server as well. It is off unless the settings name one:

```toml
[remote_panel]
address = "https://panel.example"
```

> [!IMPORTANT]
> Whoever runs that panel can ban players on this server and change what others see of it. Name only a panel that you trust. Remove the table and restart the node to end this.

`crustd panel --remote` prints a link with which the owner takes over the server in that panel.

## What it can do

| It can | It cannot |
|---|---|
| See the state of the node, the players and the bans | Run programs or read other files |
| Ban players and lift bans | Install a version or choose where updates come from |
| Choose when regular updates are installed | See the keys or the recovery phrase |
| Change the name, public address, number of players, languages, mode, line and picture | Change the Hubs, the ports, or where the game is asked |
| Have the server listed or not | Hide an address that was listed before |

The players and their bans stay in `accounts.db` on the machine of the server. If the panel is away, the server and all bans work as before.

A protected server cannot have a remote panel, because the panel would see its address.

## Protocol

Provisional. The node makes all connections, so no port has to be open for the panel. Everything is JSON over HTTPS, and the panel proves itself with the certificate of its domain. All requests are `POST` below `/crustline/v1/panel/`.

| Request | The node sends | The panel answers |
|---|---|---|
| `begin` | `{}` | `nonce`: 32 random bytes in hexadecimal. Perhaps `address`: from where the panel sees this machine, for the installer |
| `open` | `nonce`, `network`, `records` (the inception and the delegation, in hexadecimal), `signature`, `version` | `session` |
| `poll` | `answers` to earlier requests | `requests`, at the latest after 30 seconds, also if there are none |
| `leave` | `answers` | `{}`. The node stops or starts again |
| `link` | `{}` | `link`, which starts with the address of the panel |

The last three carry `Authorization: Bearer <session>`. A panel that forgets a session answers 401, and the node opens a new one.

The signature is by the working key, over `crustline/v1/remote-panel\0` and the SHA-256 of a CBOR map with the network, the ServerID, the nonce and the origin of the panel ([`remote_panel.rs`](../crates/crustline-core/src/remote_panel.rs)). It cannot be repeated or passed on to another panel.

A request has `id`, `method`, `path` and perhaps `body`. An answer has the same `id`, `status` and `body`. The node may send an answer twice when it stops. These paths exist, with the same content as in the owner panel:

`GET /api/overview`, `GET /api/players?find=&page=`, `GET` and `POST /api/bans`, `DELETE /api/bans/{player}`, `GET` and `PUT /api/updates`, `GET` and `PUT /api/card`.
