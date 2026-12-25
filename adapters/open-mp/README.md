# Crustline for open.mp

A component for [open.mp](https://open.mp) servers. Players enter with their Crustline identity, the game mode learns who they are, and a ban in the owner panel removes a player from the running game.

> [!WARNING]
> This is an experiment without a release. It is checked with official servers of open.mp 1.6.7 on Linux and Windows and with [network clients](tests/samp_client.py) that join without a game. Nobody has tried it with a real San Andreas yet.

## What a player does

```sh
crustline play --hub 'https://192.0.2.1:8443#<HubID>' <ServerID>
```

The [client](../../crates/crustline-client/README.md#play-san-andreas-multiplayer) signs in to the node of the server and starts the usual open.mp launcher or SA-MP. The game and its files are not changed.

```mermaid
sequenceDiagram
    participant C as crustline play
    participant N as Node of the server
    participant G as San Andreas
    participant S as open.mp with the component
    C->>N: Signs in with the key of the player
    N-->>C: Token, valid once within 5 minutes
    C->>G: Starts the game with the token as nickname
    G->>S: Connects under this name
    S->>N: Exchanges the token
    N-->>S: Key and nickname of the player
    S->>S: Gives the player the nickname, then lets them in
```

- The secret of the player stays in `crustline` and never reaches the game or the server.
- The token is replaced before anybody else sees the player, also in the game mode and in the chat.

## Set up a server

You need a running [node](../../crates/crustline-node/README.md) on the same machine.

1. [Build](#build) the component. Put `crustline.so` or `crustline.dll` into the directory `components` of the server.
2. Create a token for the component. Add `--home DIRECTORY` for an installed node.

   ```sh
   crustd adapter add open-mp --allow auth,events
   ```

3. Put the token into `config.json` of the server and start the server again:

   ```json
   "crustline": {
       "node": "127.0.0.1:7444",
       "token": "<token>",
       "required": false
   }
   ```

The log then says `[crustline] Connected to the Crustline node.`

| Setting | Meaning |
|---|---|
| `crustline.node` | Where the node listens for the game. Only this machine is possible |
| `crustline.token` | The token from step 2. Whoever has it can use the sign-ins of your players, so keep `config.json` private |
| `crustline.required` | `true` admits only players who signed in. By default others enter as usual, as guests |

> [!IMPORTANT]
> **Bans have full effect only with `"required": true`.** Otherwise a banned player can come back as a guest. Even then, somebody can create a new Crustline identity, which is a new player to the server.

## Use it in a game mode

Put [`crustline.inc`](crustline.inc) beside the other includes.

```pawn
#include <open.mp>
#include <crustline>

public OnPlayerConnect(playerid)
{
    new key[CRUSTLINE_KEY_SIZE];
    if (Crustline_GetKey(playerid, key))
    {
        // `key` is always the same for this person on this server.
        // Load the account that belongs to it. No password is needed.
    }
    else
    {
        // A guest.
    }
    return 1;
}
```

| Function | Result |
|---|---|
| `bool:Crustline_IsSignedIn(playerid)` | Whether the player signed in with Crustline |
| `bool:Crustline_GetKey(playerid, key[], size)` | The key of the player, 64 hexadecimal digits. `false` for a guest |

Recognize players by the key, never by the nickname. Anybody can choose any nickname that is free, also a guest.

## What happens when

| Situation | Result |
|---|---|
| The owner bans a player in the panel | The player sees the reason and is removed at once |
| The node stops or restarts | The game goes on. Nobody can sign in until the node is back. Bans that were missed are applied then |
| The nickname is taken or not allowed | The player is told to choose another one |
| The same person is already playing | The second connection is refused |
| The player sent no nickname | The name is `Player_` and the beginning of the key |

## Limits

- **After a lost connection, start again.** The game reconnects by itself, but under the nickname and without a token. The player is then a guest, or is refused with `"required": true`, and has to use `crustline play` again.
- **The game sends the token unencrypted**, as it does with everything. Somebody on the way who is faster than the player can use it. It is worthless after the first use and after 5 minutes.
- **The server waits for the node** while a player with a token enters. The node answers from memory, and one that hangs is given a quarter of a second for each step of the request.
- The messages are in English. A reason for a ban can have Latin and Cyrillic letters. Others become question marks, because the game has no Unicode.

## Build

Official open.mp servers are 32-bit, also on 64-bit systems, so the component is too.

```sh
# Debian or Ubuntu
sudo apt install cmake ninja-build git g++-multilib
cmake -S adapters/open-mp -B build/open-mp -G Ninja
cmake --build build/open-mp --target crustline
```

```powershell
# Windows, with Visual Studio
cmake -S adapters/open-mp -B build/open-mp -A Win32
cmake --build build/open-mp --config Release --target crustline
```

- For a server that was built for 64 bits, add `-DCRUSTLINE_ARCH=x86_64`, on Windows with `-A x64`.
- On Linux, the component needs the C library of the system that built it, or a newer one.
- CMake downloads the SDK of open.mp and two small libraries in fixed versions.

## Check

[`check.py`](tests/check.py) runs a Hub, a node, an official server with the component, and players. It also bans somebody in the owner panel:

```sh
cargo build --workspace
python3 adapters/open-mp/tests/check.py target/debug build/open-mp/crustline.so
```

## License

[Apache-2.0](../../LICENSE). The build uses the [open.mp SDK](https://github.com/openmultiplayer/open.mp-sdk) (MIT), [cpp-httplib](https://github.com/yhirose/cpp-httplib) (MIT), [JSON for Modern C++](https://github.com/nlohmann/json) (MIT) and headers of the [Pawn compiler](https://github.com/openmultiplayer/compiler) (zlib).
