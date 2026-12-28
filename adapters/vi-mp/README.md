# Crustline for VI:MP

A resource for servers of [VI:MP](https://vimp.app), the multiplayer for GTA. Players can enter through [the door of a Crustline node](../../crates/crustline-node/README.md#a-door-to-a-game-server-without-crustline), and everybody else enters as before. A ban of a player who has come through the door holds at both ways in.

> [!WARNING]
> This is an experiment without a release. It is checked with the official server of VI:MP 0.3.9 for Linux and with its simulated players, `vimp-bot`. Nobody has tried it with the real game yet.

The program of the server is not changed. The resource is a script that asks the node on the same machine for bans and tells it how many people play.

## Set up a server

You need a [node](../../crates/crustline-node/README.md#settings-of-an-installed-node) on the same machine.

1. Copy the directory [`crustline`](crustline) into the `resources` of the server.
2. Set this in `config/crustd.toml` of the node, with the public address of your server, and restart the node:

   ```toml
   game = "app.vimp"
   address = "192.0.2.7:7788"

   [query]
   address = "127.0.0.1:7788"

   [door]
   ```

   The node reads the name and the number of players from the game. Open the UDP port of the [door](../../crates/crustline-node/README.md#settings-of-an-installed-node). **TCP 7788 has to stay open as well**: the models, maps and other files of your resources do not go through the door.
3. Create a token for the resource:

   ```sh
   crustd adapter add vi-mp --allow status,auth,bans --home DIRECTORY
   ```

4. Add this to `server.cfg` of VI:MP, and start the server again:

   ```
   set crustline_token "<token>"
   ensure crustline
   ```

The console then says `connected to the Crustline node`. If the node listens elsewhere, add `set crustline_node "http://127.0.0.1:<port>"` before `ensure`.

Whoever has the token can ban players and use their sign-ins, so keep `server.cfg` private, and never write `setr` or `sets` in place of `set`: these show the value to players.

## Who is who

VI:MP and Crustline each have their own key for a player. At the door, each player has an address of their own, and the node says whose it is. The resource looks there once in each visit and remembers the pair of keys, so nobody has to type a code.

**A player who enters through the door for the first time is new to your server**, even if they have played there before with the launcher of VI:MP. VI:MP makes the key, the `license:`, from the address by which the player comes, and that is another one at the door. To give a player their old things back, type `license_link <new license> <old license>` in the console.

## Bans

| Situation | Result |
|---|---|
| You ban a player in the Crustline panel | The door closes at once. A player who has ever come through it is also removed from the game within about two seconds, and refused at VI:MP's own way in if they have the same `license:` there |
| You use `crustban <player number> [length] [reason]` in the game or the console | The same. The length is `30m`, `12h` or `7d`, and none bans for good. In the game it needs the permission `command.crustban` |
| You use VI:MP's own `ban` | It holds for this `license:` at both ways in to this server, but the node does not know of it |
| You lift a ban in the panel | It is lifted at both ways in |
| The node stops | The game and the last known bans stay. The door is closed |

## Limits

- **A player with two licenses is two players.** Whoever has one for the door and another one for VI:MP's own way in is banned only at the door by a ban in the panel. For bans that hold everywhere, link the two, or let the game listen only on this machine, with `endpoint_add_udp "127.0.0.1:7788"`. Then only players of Crustline can enter.
- **A new identity is a new player**, as with every ban by key.
- **VI:MP does not put out players at the door for their program files.** It treats everybody there as somebody on its own machine. It still writes `integrity: … would be refused` to its log, also for `opentrack.dll` of the OpenTrack launcher.
- The list on the Hubs shows a new number of players after up to a minute.

## Check

[`check.py`](tests/check.py) runs a Hub, a node with a door, a real server with the resource, and players. It takes about two minutes:

```sh
cargo build -p crustline-node -p crustline-hub -p crustline-client
python3 adapters/vi-mp/tests/check.py target/debug path/to/VI-MP-server-linux-x64 path/to/vimp-bot
```

It is not part of the automatic checks, because they would have to download the program of VI:MP. The releases have `vimp-bot` only for Windows, so on Linux it has to be built from the source.

## License

[Apache-2.0](../../LICENSE). Nothing here comes from the source of VI:MP, which has the GPL.
