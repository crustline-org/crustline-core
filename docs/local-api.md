# Local API

`crustd` runs beside your game server. Through the local API, the game server lets signed-in players in, hears of bans, and tells the node how many people are playing. It is plain HTTP with JSON on the same machine, so any language that can send a web request will do. For open.mp there is a [ready component](../adapters/open-mp/README.md), for FasterMP a [ready script](../adapters/fastermp/README.md), for AmericasM [another](../adapters/americasm/README.md).

For C, C++ and engines that load native libraries, there is a [library](sdk.md) that does all of this for you.

> [!IMPORTANT]
> There is no public release yet, and details may still change.

## Turn it on

Nothing listens until you add an adapter, which is any program that uses the API:

```sh
crustd adapter add my-game                    # beside server.identity
crustd adapter add my-game --home /opt/crustline   # an installed node
```

This prints a token once. Give it to the game server and keep it out of public files: whoever has it can let players in. A running node accepts it within a second, at `http://127.0.0.1:7444`.

| Command | What it does |
|---|---|
| `crustd adapter add NAME --allow auth,events` | Gives only some [rights](#requests). The default is `status,auth,events` |
| `crustd adapter list` | Lists the adapters and their rights |
| `crustd adapter remove NAME` | The token stops working within a second |

To use another port, set `listen` under `[local_api]` in `config/crustd.toml`, or pass `--local-api 127.0.0.1:PORT`. Only addresses of this machine are possible. In Docker, the container needs `--network host`.

## Try it

```sh
curl -H "Authorization: Bearer $TOKEN" http://127.0.0.1:7444/local/v1/info
```

```json
{"api": 2, "game": "org.example.game", "network": "0011223344556677", "server_id": "cb56…404b"}
```

## Let a player in

1. The player's program signs in to your node and gets a **login token**: 20 characters `A-Z2-7`, valid for 5 minutes, usable once.
2. It starts the game, which passes the token to your game server in whatever way the engine allows.
3. Your game server exchanges the token before it lets the player in:

```http
POST /local/v1/token/verify
Authorization: Bearer <token of the adapter>
Content-Type: application/json

{"token": "K7Q2M4XZ3BTA6WPLD5RH"}
```

```json
{"player": "3f1c…a90e", "nickname": "Alice", "is_new": true}
```

- `player` is who this is: 64 hexadecimal digits, always the same for this person on this server and different on every other server. Store your player data under it.
- `nickname` is what the player would like to be called, or `null`. Anybody can choose any nickname, so never use it to recognize somebody.
- `is_new` is `true` at the first sign-in.

The node answers from memory, so the game may wait for it on its main thread. Use a timeout anyway, and do not let the player in if there is no answer.

When the player leaves, send `{"player": "3f1c…a90e"}` to `/local/v1/session/end`.

> [!WARNING]
> **Whoever shows the token first is taken for the player.** If your engine sends it over an unencrypted connection, somebody on the way can steal it. The short lifetime and single use limit this but do not prevent it.

### Without a token

If the game has its own encrypted connection, the player can sign in inside it. Then there is nothing to steal. The [guide for the library](sdk.md#sign-in-inside-your-connection-l2) explains the exchange. These are the requests behind it:

1. The player's game sends a random `client_nonce`. Pass it on with the `binding`, which both ends of the connection compute and nobody else knows:

```http
POST /local/v1/auth/begin

{"client_nonce": "<64 hexadecimal digits>", "binding": "<32 to 2048 hexadecimal digits>"}
```

2. Send the whole answer to the player's game. It has `server_nonce`, `expires`, `identity` and `signature`.
3. The player's game answers with a proof. Pass it on within 30 seconds:

```http
POST /local/v1/auth/finish

{"server_nonce": "…", "player": "3f1c…a90e", "signature": "…", "nickname": "Alice"}
```

The answer is the same as for a token. [CRUST-5](spec/crust-5-sign-in.md#7-sign-in-inside-the-connection-of-a-game) defines the values.

## Remove banned players

The owner bans players in the panel. A banned player cannot sign in or use a token any more. To remove somebody who is already playing, your game server asks for events all the time:

1. Ask `GET /local/v1/events` once, before you let anybody in. It returns a `cursor`.
2. Ask `GET /local/v1/events?after=<cursor>&wait=25`. The answer comes as soon as something happens, or after 25 seconds. Use a timeout above that.
3. Handle the events, take the new `cursor`, and repeat step 2.

```json
{
  "cursor": "8c1f0a77d2e94b60-4",
  "reset": false,
  "events": [
    {"type": "ban", "player": "3f1c…a90e", "reason": "Cheating", "expires": 1798830000000}
  ]
}
```

If `reset` is `true`, you may have missed events, for example because the node has restarted. Then ask about everybody who is playing:

```http
POST /local/v1/players/check

{"players": ["3f1c…a90e", "77b0…12cd"]}
```

```json
{"banned": [{"player": "3f1c…a90e", "reason": "Cheating", "expires": null}]}
```

If the node does not answer, wait a moment and try again. It restarts when the owner changes its settings, and open login tokens are void after that. Ignore types of events that you do not know.

## Keep two lists of bans the same

A game server with a way in of its own usually has its own list of bans, by its own key of the player. An adapter can keep the two lists the same, so that a ban counts at both ways in. It needs the right `bans`, which the owner has to name:

```sh
crustd adapter add my-bridge --allow bans
```

1. Find out who is who. For players who enter [through the door of the node](../crates/crustline-node/README.md#a-door-to-a-game-server-without-crustline), `GET /local/v1/door/players` says which address each of them has in the game at the moment:

```json
{"players": [{"player": "3f1c…a90e", "address": "127.68.233.162"}]}
```

2. Read `GET /local/v1/bans` regularly. It has everybody who is banned now.
3. Copy a ban of the game with `POST /local/v1/bans/add`. It replaces an earlier ban of the player, ends their visit at the door, and is in the list when the answer comes:

```json
{"player": "3f1c…a90e", "reason": "Cheating", "expires": 1798830000000}
```

4. When the game lifts it, send `{"player": "3f1c…a90e"}` to `/local/v1/bans/lift`. The answer says in `lifted` whether there was a ban. This lifts any ban, also one that the owner has made in the panel.

Remember which side has made each ban, or a lifted one comes back from the other list. Never copy a ban by address: the addresses at the door belong to the node, and somebody else can have the same one later.

## Tell the status

```http
PUT /local/v1/status

{"name": "My server", "players": 12, "max_players": 50}
```

`name` is optional. If players wait for a free place, say how many in the optional field `queue`. Repeat the request at least every 60 seconds, for example every 20, and after changes. If you stop, the node takes the game for stopped and withdraws the server from the catalogs, unless it can [ask the game](../crates/crustline-node/README.md#openmp-and-sa-mp) by itself.

The optional field `compat` says which games fit your server. The node publishes it, and the player's client compares it with the game before it starts. The guide for the library [explains the fields](sdk.md#say-which-games-fit). A mistake in it is refused with `malformed`, and a request without it removes it.

## Requests

All paths begin with `/local/v1/`.

| Request | Right | Body | Answer |
|---|---|---|---|
| `GET info` | any | | `api`, `server_id`, `network`, `game` |
| `PUT status` | `status` | `name` (optional), `players`, `max_players`, `queue` (optional), `compat` (optional) | `{}` |
| `POST token/verify` | `auth` | `token` | `player`, `nickname`, `is_new` |
| `POST auth/begin` | `auth` | `client_nonce`, `binding` | `server_nonce`, `expires`, `identity`, `signature` |
| `POST auth/finish` | `auth` | `server_nonce`, `player`, `signature`, `nickname` (optional) | `player`, `nickname`, `is_new` |
| `POST session/end` | `auth` | `player` | `{}` |
| `POST players/check` | `auth` | `players`, at most 1000 | `banned` |
| `GET events?after=&wait=` | `events` | | `cursor`, `reset`, `events` |
| `GET door/players` | `bans` | | `players` |
| `GET bans` | `bans` | | `bans` |
| `POST bans/add` | `bans` | `player`, `reason` (optional, up to 200 characters), `expires` (optional) | `{}` |
| `POST bans/lift` | `bans` | `player` | `lifted` |

`api` in the answer to `info` is 2 or more if the node has the last four.

Times are in Unix milliseconds. `expires` is `null` for a ban without an end. Ignore fields that you do not know: new ones can be added within `/local/v1`, and nothing is removed.

## Errors

```json
{"error": "token_invalid", "message": "the token is unknown, used or too old"}
```

`error` is for programs and does not change. `message` is for people.

| Status | `error` | Meaning |
|---|---|---|
| 400 | `malformed` | The request is wrong. The message says what |
| 401 | `no_access` | The token of the adapter is missing or unknown |
| 403 | `missing_right` | The adapter may not do this |
| 403 | `token_invalid` | The login token is unknown, used or too old. The player has to sign in again |
| 403 | `unproven` | `auth/finish`: the proof is wrong, too late, or was used already |
| 403 | `banned` | The player is banned. `reason` and `expires` say more |
| 403 | `forbidden` | The request came from a website, or for a host other than this machine |
| 404 | `unknown_player` | `bans/add`: the player has never signed in here |
| 404 | `unknown_method` | This version of `crustd` does not have this request |
| 500 | `internal` | The node failed. Its log says why |

## What an adapter cannot do

No request returns a key or signs a record. Only an adapter with the right `bans` can ban, and the owner sees its bans in the panel and can lift them there. An adapter with the right `auth` decides who enters its own game and nothing else, and one without it cannot let anybody in. What a player signs for a game is of no use at the node. Requests from a browser are refused, so a website cannot reach the API of a machine that shows it.
