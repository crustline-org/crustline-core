# Crustline for FasterMP

A resource for servers of FasterMP, the multiplayer for GTA. Players can enter through [the door of a Crustline node](../../crates/crustline-node/README.md#a-door-to-a-game-server-without-crustline), and everybody else enters as before. A ban of a player who has shown who they are holds at both ways in.

> [!WARNING]
> This is an experiment without a release. It is checked with the official server of FasterMP build 199 (protocol 11) for Windows, under Wine, and with the `bot` of that server, which joins without a game and runs no client scripts. Nobody has tried it with the real game yet.

The program of the server is not changed. The resource is a script that asks the node on the same machine for bans and tells it how many people play.

## Set up a server

You need a [node](../../crates/crustline-node/README.md#settings-of-an-installed-node) on the same machine.

1. Copy the directory [`crustline`](crustline) into `resources` of the server.
2. Add this to `config/crustd.toml` of the node, and restart the node:

   ```toml
   [door]

   [game_certificate]
   file = "/path/to/server/sixm-server.cert"
   name = "sixm"
   ```

   `address` is the address of the FasterMP server, by default with port 30120. Open the UDP port of the [door](../../crates/crustline-node/README.md#settings-of-an-installed-node). The certificate is for the program of the player: FasterMP accepts a server only by the SHA-256 of its certificate.
3. Create a token for the resource:

   ```sh
   crustd adapter add fastermp --allow status,auth,bans --home DIRECTORY
   ```

4. Add this to `server.toml` of FasterMP. If the tables exist already, add only the lines. Then start the server again:

   ```toml
   [convars]
   crustline_token = "<token>"
   crustline_max_players = 64 # as max_players of the server

   [network.resources]
   crustline = ["127.0.0.1:7444"]
   ```

The log then says `connected to the Crustline node`. If the node listens elsewhere, change the address under `[network.resources]` and add `crustline_node = "http://127.0.0.1:<port>"` under `[convars]`.

Whoever has the token can ban players and use their sign-ins, so keep `server.toml` private.

> [!WARNING]
> **A public node shows a server that FasterMP hides.** `who = "friends"` or `"private"` keeps the server off the list of FasterMP, but is no lock: whoever has the address gets in. A node with `visibility = "public"` tells the Hubs this address. So do not set one up for a server that only invited people should find.

## Who is who

FasterMP and Crustline each have their own key for a player, and a script does not see from where somebody comes. So each player shows once who they are:

```text
/crustline <code>
```

The code comes with the sign-in, for example from `crustline join --door`. It is valid once within five minutes. The server then remembers the pair of keys.

A launcher can do this for the player. Before the game joins, it writes `{"code": "<code>"}` into the file where FasterMP keeps the values of this resource for this server, and [`client.luau`](crustline/client.luau) sends it on:

```text
%LOCALAPPDATA%\larp\mods-data\sixm\resources\kept\<SHA-256 of the certificate>\crustline.store.json
```

It should give the game the address of the door as `localhost:<port>`, not as `127.0.0.1:<port>`. FasterMP takes the second for a server of the player's own and unlocks its commands for developers there, if the player has set `SIXM_DEV_CONSOLE`.

## Bans

| Situation | Result |
|---|---|
| You ban a player in the Crustline panel | The door closes at once. A player who has shown their key is also removed from the game within about two seconds, and refused at FasterMP's own way in |
| You use `/crustban #id [length] [reason]` in the game | The same. The length is `30m`, `12h` or `7d`, and none bans for good. Only for admins and the console |
| You use FasterMP's own `/ban` | It holds at both ways in to this server, but the node does not know of it |
| You lift a ban in the panel | It is lifted at both ways in |
| The node stops | The game and the last known bans stay. The door is closed |

## Limits

- **A player who has never used `/crustline` is banned only at the door** by a ban in the panel. For them, use `/ban` as well.
- **A new identity is a new player**, as with every ban by key.
- **Someone without a launcher that hands over the code types it.**
- The list on the Hubs shows a new number of players after up to a minute.

## Check

[`check.py`](tests/check.py) runs a Hub, a node with a door, a real server with the resource, and players:

```sh
cargo build -p crustline-node -p crustline-hub -p crustline-client
python3 adapters/fastermp/tests/check.py target/debug path/to/sixm-server
```

It is not part of the automatic checks, because they would have to download the program of FasterMP.

## License

[Apache-2.0](../../LICENSE). Nothing here comes from the source of FasterMP, which has the GPL.
