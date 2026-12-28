# Crustline for AmericasM

A resource for servers of AmericasM, the multiplayer for GTA. Players can enter through [the door of a Crustline node](../../crates/crustline-node/README.md#a-door-to-a-game-server-without-crustline), and everybody else enters as before. A ban of a player who has come through the door holds at both ways in.

> [!WARNING]
> This is an experiment without a release. It is checked with the official server of AmericasM 6.3.1 for Linux and with the simulated players of its `americasm-cli`. Nobody has tried it with the real game yet.

The program of the server is not changed. The resource is a script that asks the node on the same machine for bans and tells it how many people play.

## Set up a server

You need a [node](../../crates/crustline-node/README.md#settings-of-an-installed-node) on the same machine.

1. Copy the directory [`crustline`](crustline) into `resources` of the server.
2. Add this to `config/crustd.toml` of the node, and restart the node:

   ```toml
   [door]
   ```

   `address` is the address of the AmericasM server, by default with port 30120. Open the UDP port of the [door](../../crates/crustline-node/README.md#settings-of-an-installed-node). The port for downloads of the server, by default TCP 30122, stays open as before: the files do not go through the door.
3. Create a token for the resource:

   ```sh
   crustd adapter add americasm --allow status,auth,bans --home DIRECTORY
   ```

4. Add this to `server.toml` of AmericasM. If the tables and lists exist already, add only what is missing. Then start the server again:

   ```toml
   [resources]
   enabled_resources = ["crustline"] # and those that are there

   [security]
   script_player_ips = true
   allow_loopback_admin = false

   [capabilities]
   allow_http_resources = ["crustline"]
   private_backend_hosts = ["127.0.0.1:7444"]

   [convars]
   crustline_token = "<token>"
   ```

The log then says `connected to the Crustline node`. If the node listens elsewhere, change the address in `private_backend_hosts` and add `crustline_node = "http://127.0.0.1:<port>"` under `[convars]`.

Whoever has the token can ban players and use their sign-ins, so keep `server.toml` private. Other scripts of the server can read it.

> [!WARNING]
> **`allow_loopback_admin` has to stay off.** Players at the door look like programs on this machine, and it would make all of them admins.

> [!WARNING]
> **A public node shows the address of the server.** AmericasM hides it in its own list with `sv_privacy`. A node with `visibility = "public"` tells it to the Hubs.

## Who is who

AmericasM and Crustline each have their own key for a player. At the door, each player has an address of their own, and the node says whose it is. The resource looks there once in each visit and remembers the pair of keys, so nobody has to type a code. That is what `script_player_ips` is for. It lets every script of the server see the addresses of players.

## Bans

| Situation | Result |
|---|---|
| You ban a player in the Crustline panel | The door closes at once. A player who has ever come through it is also removed from the game within about two seconds, and refused at AmericasM's own way in |
| You use `crustban <player number> [length] [reason]` in the game or the console | The same. The length is `30m`, `12h` or `7d`, and none bans for good. In the game it needs the permission `command.crustban` |
| You use AmericasM's own `ban` | It holds at both ways in to this server, but the node does not know of it |
| You lift a ban in the panel | It is lifted at both ways in |
| The node stops | The game and the last known bans stay. The door is closed |

## Limits

- **A player who has never come through the door is banned only there** by a ban in the panel. For them, use `ban` as well.
- **A new identity is a new player**, as with every ban by key.
- **`max_players_per_address` does not count players at the door.** AmericasM never limits addresses of its own machine.
- **With `sv_pureMode`, AmericasM may refuse a launcher that puts a module of its own into the game.** Add the file to `allowed_mods`.
- The list on the Hubs shows a new number of players after up to a minute.

## Check

[`check.py`](tests/check.py) runs a Hub, a node with a door, a real server with the resource, and players. It takes about two minutes:

```sh
cargo build -p crustline-node -p crustline-hub -p crustline-client
python3 adapters/americasm/tests/check.py target/debug path/to/americasm-linux-x86_64
```

It is not part of the automatic checks, because they would have to download the program of AmericasM.

## License

[Apache-2.0](../../LICENSE). Nothing here comes from the source of AmericasM, which has the AGPL.
