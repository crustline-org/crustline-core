# Crustline client

Asks several Hubs for servers, verifies every record, merges the results and signs the player in. The library is also what the [node](../crustline-node/README.md) uses to publish and what the [launcher](https://github.com/crustline-org/crustline-launcher) is built on.

> [!WARNING]
> This is an experiment. The program stores the secret of the player without a password, unless [the keeper](#keep-the-secret-away-from-other-programs) has it. A program that uses the library can [encrypt it](src/profile.rs) with `Profile::create_protected`.

```sh
crustline servers --network 0011223344556677 --hub 'https://127.0.0.1:8443#<HubID>' --hub 'https://127.0.0.1:8444#<HubID>'
crustline find --network 0011223344556677 --hub 'https://127.0.0.1:8443#<HubID>' <ServerID>

crustline create-player --network 0011223344556677
crustline join --hub 'https://127.0.0.1:8443#<HubID>' --allow-network 127.0.0.0/8 <ServerID>
```

## Move to another computer

`create-player` shows a recovery phrase of 24 words once. On the new computer, enter it with the same network:

```sh
crustline restore-player --network 0011223344556677
```

Every server recognizes the player, because the key for each server comes from the phrase and the ServerID. Three things to know:

- **The phrase does not contain the list of servers.** Join each of them once more by its ServerID, with a `--hub`.
- **Both computers work.** The old one stays signed in as the same player, and there is no way yet to shut out only one of them.
- **A player already on the computer is not replaced.** Choose another file with `--player`, and name it in `join`, `play` and `launch` too.

Without a terminal, the phrase is read from the standard input. It is not an option of the command, because other programs can see those.

## Keep the secret away from other programs

On Windows, the [Crustline service](../../docs/player-keeper.md) can hold the secret instead of the file. Programs then get signatures from it, never the secret:

```sh
crustline create-player --keeper --network 0011223344556677
```

A player from before enters the 24 words in the window that `crustline-chip.exe player` opens, from a console with "Run as administrator". After that, `crustline move-player` compares the two and removes the secret from the file.

## Find and join servers

All Hubs are asked at the same time. After 4 seconds the client uses what has arrived, even from a Hub that stopped in the middle of its answer, and says which Hubs did not finish.

`join` saves the server. The next time it connects directly, without any Hub, and asks the Hubs only if the server is no longer at the saved address.

A server chooses the addresses in its announcement, so `join` connects only to public ones. Otherwise a server could make its players send requests into their own networks. For a server on this machine or in a local network, name the network with `--allow-network`, for example `192.168.1.0/24`.

A Hub cannot add a server that does not exist, change what a server says about itself, or hide a server that another Hub returns. Everything a server says about itself, such as its name and number of players, is only its own word.

## Start a game

```sh
crustline launch --hub 'https://192.0.2.1:8443#<HubID>' --setup game.json <ServerID> -- ./game --its-options
```

signs in like `join`, checks that the game fits the server, and starts it. The game has to contain the [Crustline library](../../docs/sdk.md). It asks this program for tokens and proofs, for this server only, and never gets the secret. Other programs cannot ask, because only the game is told the password.

| Option | Meaning |
|---|---|
| `--nickname NAME` | What to be called in the game |
| `--setup FILE` | Comes with the game and [says what it is](../../docs/sdk.md#say-which-games-fit) |
| `--accept-unknown` | Start even if it is not known whether the game fits the server |

## Finding Hubs

One `--hub` is enough. The client finds others until it can ask three, or as many as `--ask` says, and remembers in `hubs.txt` those that have answered. From then on it works without `--hub`, even if the first Hub is gone.

| It learns addresses from | When |
|---|---|
| The Hubs that it asks | Fewer Hubs than `--ask` are named |
| The game server after signing in, which names the Hubs that show it | Fewer than ten Hubs are in the list |
| `hubs.txt`, one address per line. `--hub-list` chooses another file, such as a list from a friend | Always |

- **An address is only a claim.** A Hub is used and remembered only after it has proven its identity.
- **Different networks come first.** Hubs in the same IPv4 /16 or IPv6 /32 as another one are used only if there are not enough others, because one operator could run all of them.
- **Local addresses are refused**, like those of game servers. `--allow-network` permits them.
- **Every Hub that is asked sees the address of the player.** `--ask 1` with one `--hub` asks only that one for servers. The client still greets others to fill its list, but does not tell them what it looks for.

## Play San Andreas Multiplayer

```sh
crustline play --hub 'https://192.0.2.1:8443#<HubID>' <ServerID>
```

signs in like `join` and starts the game. On Windows it uses the open.mp launcher if it is installed, and SA-MP otherwise. On Linux it uses [Wine](https://www.winehq.org) and prefers SA-MP. The server needs the [Crustline component for open.mp](../../adapters/open-mp/README.md).

The game gets a one-time token in place of the nickname, and the server exchanges it for the player. The secret stays in this program. SA-MP reads the nickname only from its settings in the registry, so it is replaced there for the moment of the start.

**On Linux**, a game in a folder `drive_c` is started in the Wine prefix around it. For another prefix or another Wine, set `WINEPREFIX` or `WINE`. The nickname has to be given with `--nickname`.

| Option | Meaning |
|---|---|
| `--nickname NAME` | What to be called in the game. By default, on Windows, the nickname from the settings of SA-MP |
| `--game-directory DIRECTORY` | Where `gta_sa.exe` is, if SA-MP does not know it |
| `--no-start` | Only prints the address and the token. Enter them in another launcher as the address and the nickname within 5 minutes |

Starting the game has not been tried with a real San Andreas yet. With Wine 9, a small program in its place got the address and the token.
