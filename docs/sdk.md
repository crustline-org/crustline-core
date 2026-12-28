# Connect your game

This guide is for developers of games and engines. With the Crustline library, your game server lets players in by an identity that no central service issues, hears of bans, and appears in the server list. The library has a C interface, so it works from C, C++ and everything that loads native libraries.

If your game server cannot load one, use the [local API](local-api.md) directly: it is plain HTTP. For open.mp there is a [ready component](../adapters/open-mp/README.md), for FasterMP a [ready script](../adapters/fastermp/README.md), for AmericasM [another](../adapters/americasm/README.md).

> [!IMPORTANT]
> There is no public release yet. Build the library from source, and expect details to change.

## How it works

```mermaid
flowchart LR
    subgraph player["Computer of the player"]
        launch["crustline launch<br/>holds the player's key"] --- game["Your game<br/>+ library"]
    end
    subgraph owner["Computer of the server owner"]
        server["Your game server<br/>+ library"] --- node["crustd<br/>holds the server's key"]
    end
    game <-->|your own protocol| server
    launch -->|sign-in| node
```

- **No keys in your code.** The library only talks to the program beside it. A mod or a bug in the game cannot take the player's identity.
- **Your protocol stays yours.** The library opens no connection to another machine. You carry one or two short messages over the connection that your game has anyway.
- **No surprises in your process.** It never calls you back, installs no signal handlers, and turns its own failures into error codes.

## Choose a level

| | **L0** | **L1** | **L2** |
|---|---|---|---|
| Needs from your game | Nothing | Sends one short text to the server | A connection with TLS 1.3 or similar |
| Server list and status | Yes | Yes | Yes |
| Identity of players, bans | No | Yes | Yes |
| Somebody on the way can take over a sign-in | | **Yes**, if your connection is not encrypted and checked | No |

Take L2 if your game encrypts its connection, and L1 otherwise.

## Build the library

You need [Rust](https://www.rust-lang.org/tools/install).

```sh
cargo build --release -p crustline-sdk
```

| System | Files in `target/release` |
|---|---|
| Linux | `libcrustline_sdk.so`, or `libcrustline_sdk.a` for static linking |
| Windows | `crustline_sdk.dll` with `crustline_sdk.dll.lib`, or `crustline_sdk.lib` for static linking |

The header is [`crustline.h`](../crates/crustline-sdk/include/crustline.h). It describes every function, and the rest of this guide shows how they work together.

## The game server

The owner runs [`crustd`](../crates/crustline-node/README.md) beside your game server, and gives your server access to it once:

```sh
crustd adapter add my-game
```

This prints a token for your configuration. Then connect, and tell the status after every change:

```c
#include <crustline.h>

crust_node *node;
if (crust_node_attach("{\"token\": \"...\"}", &node) != CRUST_OK) {
    fprintf(stderr, "Crustline: %s\n", crust_last_error());
}
crust_set_status(node, "{\"players\": 0, \"max_players\": 50}");
```

This succeeds even if `crustd` starts later. The library connects in the background, comes back after a restart of `crustd`, and repeats the status.

In every frame, take the events. This never waits:

```c
char *event;
while (crust_poll_event(node, &event) == CRUST_OK) {
    char *type = NULL, *player = NULL;
    crust_json_get(event, "/type", &type);
    if (type != NULL && strcmp(type, "ban") == 0) {
        crust_json_get(event, "/player", &player);
        remove_from_game(player);        /* if they are there */
    }
    crust_string_free(player);
    crust_string_free(type);
    crust_string_free(event);
}
```

When a player leaves, call `crust_session_end(node, player)`.

> [!NOTE]
> If players sign in on another thread than the one that takes the events, a ban can arrive before that thread has added the player to the game. Then remember the ban and look for it when you add somebody.

## The player's side

The player starts your game through the client, which signs in to the server first:

```sh
crustline launch --hub 'https://192.0.2.1:8443#<HubID>' --nickname Alice --setup my-game.json <ServerID> -- ./my-game
```

In the game, ask where to connect:

```c
crust_client *client;
int code = crust_client_open(&client);
if (code == CRUST_ERR_NO_SESSION) {
    /* Not started through Crustline. */
}
char *info;
crust_client_info(client, &info);   /* {"name": ..., "addresses": [{"host": ..., "port": ...}]} */
```

### A list of servers inside the game

A launcher can let the game show its list, so that players change the server without leaving the game:

```c
char *servers, *info;
crust_client_servers(client, &servers);          /* {"servers": [{"server_id": ..., "name": ..., "players": ..., "fit": "yes"}]} */
crust_client_choose(client, server_id, &info);   /* the same as crust_client_info, for the new server */
```

- Close the connection to the old server, call `crust_client_choose`, then connect and sign in as before. Tokens and proofs are for the new server from that moment.
- `CRUST_ERR_REFUSED` means that the player cannot join there, for example because of a ban or a game that does not fit. Nothing has changed then.
- `CRUST_ERR_NO_ACCESS` means that the program that started the game has no list. `crustline launch` has none.
- Take the language of your list from `language` in `crust_client_info`. It is what the player chose in the launcher. If it is `null`, follow the system.

## Sign in with a token (L1)

```mermaid
sequenceDiagram
    participant G as Your game
    participant S as Your server
    G->>G: crust_client_token
    G->>S: token
    S->>S: crust_token_verify
    S-->>G: welcome, or goodbye
```

```c
/* Game. Can take seconds, so not in the main thread. */
crust_client_token(client, &token);

/* Server */
char *result = NULL;
int code = crust_token_verify(node, token, &result);
if (code == CRUST_OK) {
    /* {"player": "3f1c...", "nickname": "Alice", "is_new": true} */
} else if (code == CRUST_ERR_BANNED) {
    /* {"reason": "Cheating", "expires": null} */
} else {
    /* Do not let them in. crust_last_error() says why. */
}
crust_string_free(result);
```

`player` is who this is: always the same for this person on this server, and different on every other server. Store your data under it. Anybody can choose any nickname.

> [!WARNING]
> **Whoever shows the token first is taken for the player.** If your connection is not encrypted, or the game does not check whom it is connected to, somebody on the way can take the token and use it. That it works once and for five minutes limits this but does not prevent it.

## Sign in inside your connection (L2)

Here the player signs a statement that is good for exactly one connection. A stolen one is worthless, and the game notices if it is connected to somebody else.

```mermaid
sequenceDiagram
    participant G as Your game
    participant S as Your server
    Note over G,S: TLS 1.3 handshake, any certificate
    Note over G: binding = exported key
    Note over S: binding = exported key
    G->>S: hello (crust_client_hello)
    S-->>G: challenge (crust_auth_begin)
    G->>S: proof (crust_client_prove)
    S->>S: crust_auth_finish
    S-->>G: welcome, or goodbye
```

Both sides compute the **binding** from their own end of the connection. With OpenSSL:

```c
uint8_t binding[32];
SSL_export_keying_material(tls, binding, sizeof binding,
                           "EXPORTER-My-Game", 16, NULL, 0, 0);
```

- The certificate can be self-signed and needs no check. `crust_client_prove` fails if the connection does not end at the server that the player has chosen. Then close it, and do not offer to continue.
- Use TLS 1.3. With another protocol, the binding has to be a secret or a hash that covers the whole handshake, including what both ends have contributed.
- **Never send the binding**, and never use a value that somebody else can know or choose, such as a session number.

## Say which games fit

A server says what it needs, and your game says what it is. The client compares the two before it starts the game, so players do not end up on servers where they cannot play.

The server puts this into its status as `compat`:

```json
{
  "engine": "org.example.engine",
  "protocol": {"name": "example", "min": 3, "max": 4},
  "builds": ["1.0", "1.1"],
  "component": {"name": "my-game", "min": "1.0.0"},
  "capabilities": ["voice"],
  "adapter": {"id": "org.example.game", "api": 1, "min": "1.0.0", "publisher": "a7a7…"}
}
```

The game comes with this file, which the launch command names with `--setup`:

```json
{
  "game": "org.example.game",
  "engine": "org.example.engine",
  "protocol": {"name": "example", "version": 4},
  "build": "1.1",
  "components": {"my-game": "1.2.0"},
  "capabilities": ["voice"],
  "adapters": [{"id": "org.example.game", "api": 1, "version": "1.2.0", "publisher": "a7a7…"}]
}
```

| Field | Fits if |
|---|---|
| `game` | It is the `--game` of the server's node |
| `engine` | Equal |
| `protocol` | The names are equal, and the version is between `min` and `max` |
| `builds` | The game's build is in the list |
| `component` | It is installed, with a version between `min` and `max`. `max` is optional |
| `capabilities` | The game has all of them |
| `adapter` | The same `id`, `publisher` and `api`, and at least the version `min` |

If one field does not fit, the game does not start. If a field is missing on either side, the result is **unknown**, and the player has to add `--accept-unknown`. Only `capabilities` can be left out without that effect.

The adapter is whatever connects the game to Crustline. If your game contains the library, name the game itself. `publisher` is 64 lowercase hexadecimal digits that stand for you, such as a public key of yours. The name and the key only have to match. The client never downloads an adapter because a server asks for it.

Texts have at most 64 bytes, and lists at most 16 items.

## Errors

| Code | Usual reason | What to do |
|---|---|---|
| `CRUST_ERR_ARGUMENT` | Wrong JSON, `NULL`, or a binding that is too short | Fix the call |
| `CRUST_ERR_UNREACHABLE` | `crustd` does not run | Keep the players who are in the game. New ones cannot sign in until it is back |
| `CRUST_ERR_NO_ACCESS` | The adapter was removed, or lacks a right | Tell the owner to add it again |
| `CRUST_ERR_REFUSED` | A used or old token, or a proof from another connection | Do not let the player in |
| `CRUST_ERR_BANNED` | | Tell the player the reason |

Background problems arrive as the event `problem`, once for each change.

## Try the test game

[`test-game`](../test-game/README.md) is a small chat room in C that does all of this at every level, in about 550 lines. It is the best starting point for your own integration.

## What is not there yet

| Missing | Until then |
|---|---|
| Links to accounts of your game | Keep a table from `player` to your accounts |
| Bindings for C#, Python and other languages | Call the C interface, or the [local API](local-api.md) |
| Unix sockets and named pipes to `crustd` | It uses `127.0.0.1` with a token |
| Updates of the library through Crustline | Ship it with your game |

Nobody outside this project has connected a game with this guide yet. If something does not work or is unclear, open an issue.
