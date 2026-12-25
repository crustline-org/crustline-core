# Test game

A chat room for up to eight players, in C. It shows how a game uses the [Crustline library](../docs/sdk.md), and the tests of the library run with it. It is not meant to be fun.

| File | Contents |
|---|---|
| [`server.c`](server.c) | The game server: sign-in, status, bans |
| [`client.c`](client.c) | The game of a player |
| [`common.h`](common.h) | Lines of text over TCP, encrypted at level L2 |
| [`levels/`](levels) | What each server needs, and what each game has |
| [`check.py`](check.py) | Plays everything automatically |

## Levels

| Level | Connection | Sign-in |
|---|---|---|
| L0 | TCP | None. Players only say a name |
| L1 | TCP | A token. Fine for a test, but somebody on the way could take it |
| L2 | TLS 1.3 | Bound to the connection |

The three count as games with different protocols, so that the compatibility check has something to tell apart.

## Check it

Linux with OpenSSL 3 and its headers (`libssl-dev` on Debian):

```sh
cargo build --workspace
make -C test-game
python3 test-game/check.py target/debug
```

This starts a Hub, a node and a game server for each level, and several players. It also steals a token, decrypts a connection on the way, bans players, and restarts the nodes.

## Play it

With a running [Hub and node](../crates/crustline-node/README.md) for the game `org.example.arena`, whose public address is `127.0.0.1:27015`:

```sh
crustd adapter add arena
CRUSTLINE_TOKEN=<token> test-game/build/arena-server 27015 L2 test-game/levels/L2-server.json

crustline launch --hub '<Hub>' --allow-network 127.0.0.0/8 --nickname Alice \
    --setup test-game/levels/L2-setup.json <ServerID> -- test-game/build/arena-client L2
```

Every line you type is said in the room. Ctrl+D leaves it.
