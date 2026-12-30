# Install a node

The Crustline node runs beside your game server. It announces the server to several Hubs and signs players in. This guide is for owners of game servers.

> [!IMPORTANT]
> **This is an early release, 0.1.0.** One person signs it for now, with two of three keys. More signers and hardware keys will take their places later, and installed nodes follow that change by themselves. The installer for Linux has made a node on a clean machine. The one for Windows has not been tried outside the automatic checks yet.

The RepoID of the releases is:

```text
e109ad2c1dea4df4142750d69423249c35cca875e29f6d9a7e8d9af9932107e4
```

## Before you start

| You need | Why |
|---|---|
| 64-bit Linux with systemd, 64-bit Windows, or Docker | The node runs as a service |
| Administrator rights | To create the service. The node itself runs without them |
| The public address of your game server | Players connect to it directly |
| TCP port 7443 reachable from the internet | Players sign in there. For a public server, the [panel](../crates/crustline-node/README.md#is-the-port-open) shows whether Hubs can reach it |
| The same port for UDP, only with `--door` | Players enter a game server that does not know Crustline [through the node](../crates/crustline-node/README.md#a-door-to-a-game-server-without-crustline) |
| The RepoID from an independent source | To recognize a fake installer |
| Pen and paper | For the recovery phrase |

**The RepoID** names the repository whose signatures your node will accept for updates. Get it from somewhere other than the installer, such as another server owner or the page of a Hub operator. Nothing else protects the first installation.

**The recovery phrase** is 24 words that you see once. They are your server's identity. With them, you can move the server to another machine. Without them, a lost machine means a lost server.

## Linux

```sh
curl -fsSL https://github.com/crustline-org/crustline-core/releases/latest/download/install.sh | sh
```

To look at the script before it runs:

```sh
curl -fsSLO https://github.com/crustline-org/crustline-core/releases/latest/download/install.sh
less install.sh
sh install.sh
```

The installer shows the RepoID and asks you to compare it. It then downloads the newest signed version, asks about your server and [when to update it](#updates), shows the recovery phrase, and starts the node. If your game is SA-MP or open.mp, start the game server first: the installer takes the name and the number of players from it. At the end, it tells you which Hubs list your server.

### Without questions

For FasterMP, the installer can do all of it alone. Start the game server first.

```sh
curl -fsSL https://github.com/crustline-org/crustline-core/releases/latest/download/install.sh |
    sh -s -- install --auto --remote-panel https://panel.example \
    --repo-id e109ad2c1dea4df4142750d69423249c35cca875e29f6d9a7e8d9af9932107e4
```

It finds the running game server, takes the name, the port and the number of players from its `server.toml`, connects both, opens the port of the node in the firewall of the machine, and prints a link to a [panel on another machine](remote-panel.md). Whoever runs that panel can ban players on your server, so name only one you trust. The server is in no list until you decide so in the panel, and updates are installed by themselves at night.

- With `--code CODE` from a page of that panel, the page shows how the installation goes and asks the questions: which game servers to connect, and when to restart them. Whoever has that page manages the servers. If no game server is running, the installer waits for it.
- Without a code, restart the game server once afterwards. The installer does not do it then, because people may be playing.
- Every game server gets a node of its own. The first is in `/opt/crustline`, the next in `/opt/crustline-2` with the command `crustline-setup-2`, the service `crustline-2` and other ports.
  A directory that holds something else is left alone, and the node takes the next one. If the game server already uses a running node in another directory, the installer stops and changes nothing. Name that directory in `CRUSTLINE_ROOT` to keep the identity of the server.
- The earlier `server.toml` stays beside the new one as `server.toml.before-crustline`. A later change makes `server.toml.before-crustline-2` and so on.
- The recovery phrase is in a file that the installer names. Write it down and delete the file. Removing the node does not delete it.
- Without a code, if there are several game servers or none is running, add `--server DIRECTORY`. If the machine is behind a router and the panel cannot tell its address, add `--address HOST:PORT`.
- The firewall can be `ufw`, `firewalld`, or rules for `nft` or `iptables`. For such rules, the service `crustline-firewall` adds two of its own right before everything else is refused, and removes them when it stops. It changes no file with rules. After you load your rules by hand, run `sudo crustline-setup open-ports`. The firewall of a hosting provider is a different one, and only its control panel can open it.
- Running it again changes nothing that is already in order.

`sudo crustline-setup panel` prints a new link. With `--local`, it is the panel on the machine itself.

## Windows

Download [`crustline-setup-windows-x86_64.exe`](https://github.com/crustline-org/crustline-core/releases/latest/download/crustline-setup-windows-x86_64.exe), run it and allow it to make changes. Windows warns about an unknown publisher, because the file has no signature of Windows yet. It asks the same questions, creates the service *Crustline node*, and opens the port in the Windows firewall.

## Docker

> [!NOTE]
> Release 0.1.0 has no container image yet. The commands below show how it will work.

```sh
docker volume create crustline
docker run --rm -it -v crustline:/crustline <image> configure
docker run -d --name crustline --restart unless-stopped \
    -p 7443:7443 -v crustline:/crustline <image>
```

The volume holds the identity, settings and data, and has to be on a local disk. To get an image without a registry, download it with the Linux installer, which verifies it like any other release:

```sh
./crustline-setup-linux-x86_64 --root ./crustline-trust image --repo-id e109ad2c1dea4df4142750d69423249c35cca875e29f6d9a7e8d9af9932107e4 --output crustline.tar
docker load --input crustline.tar
```

The container needs `--network host` in place of `-p` for two things: to ask an SA-MP or open.mp server on the same machine for its name and players, and to open the [panel](../crates/crustline-node/README.md#owner-panel). Use it with `configure` as well.

A container never updates itself. Replace the image and start a new container with the same volume.

## Everyday use

On Linux and Windows, run these as administrator. On Windows, the program is in `C:\Program Files\Crustline\boot`. In Docker, put `docker exec crustline` in front.

| Command | What it does |
|---|---|
| `crustline-setup status` | Shows the version, the ServerID and which Hubs list the server |
| `crustline-setup panel` | Shows a one-time link to the panel of your server, for a browser on the same machine |
| `crustline-setup update --check` | Shows whether there is a newer version |
| `crustline-setup update` | Installs it and restarts the node |
| `crustline-setup update --previous` | Goes back to the version before |
| `crustline-setup hub on` | Also runs a [Hub of your own](#your-own-hub) |
| `crustline-setup uninstall` | Removes the program and keeps the identity, settings and data |

**Settings** are in `config/crustd.toml` in the installation directory, which is `/opt/crustline` on Linux and `C:\Program Files\Crustline` on Windows. Most of them can also be changed in the panel, which applies them at once. After editing the file, restart the service. [The node's README](../crates/crustline-node/README.md#settings-of-an-installed-node) explains them.

**Messages** are shown by `journalctl -u crustline` on Linux and `docker logs crustline` in Docker. On Windows, they are in `data\crustd.log`.

## Updates

> [!IMPORTANT]
> Important updates are installed by themselves, and you cannot turn that off. You decide only about regular ones.

The system looks for new versions about every half hour.

| Release | What it is | When it is installed |
|---|---|---|
| **Regular** | An ordinary new version | Your choice: after 3 days, from 02:00 to 05:00, while nobody plays. Or only by you |
| **Critical** | Closes a security hole | When nobody plays, but at most a day after your node has seen it |
| **Mandatory** | Needed to stay compatible with other servers and Hubs | From 02:00 to 05:00 while nobody plays, but at most a week after your node has seen it |

You can change the hours and the number of players that are too many. After the day or the week, an important update no longer waits for them.

**Why this is not your choice.** One server with a known hole endangers its players, and an outdated one stops working with the others. The price is trust: whoever holds enough signing keys can bring a program to all these servers. That is why important updates need more signatures than regular ones, and no single person can publish one. Nobody can switch your server off. If an update cannot be installed, the present version goes on.

**Two kinds of nodes do not update themselves.** A [protected server](#public-private-or-protected) would show its address to the Hubs, and in Docker you replace the image. Please watch for new versions there.

**An update interrupts only new sign-ins**, for some seconds. The game server is never restarted. The node sees players only in SA-MP and open.mp servers, so for other games the installer asks whether to install regular updates anyway.

**A new version is on trial for 10 minutes.** If it does not start, or players cannot sign in, the version before comes back by itself. That takes about two minutes. New accounts and bans are kept. The failed version is not installed again, unless you ask for it with `crustline-setup update --version <version>`. An update also survives a power failure at any moment.

If you notice a problem later, go back with `crustline-setup update --previous`. This works after important updates too. The next version is installed again as described above. `crustline-setup status` shows what is available, what it waits for and what has failed.

To change your choice, open **Updates** in the owner panel, or edit `config/crustd.toml`. It applies from the next look for updates:

```toml
[update]
mode = "auto-delayed"      # regular releases: auto-delayed or manual
delay_days = 3             # regular releases
window = "02:00-05:00"     # local time, "00:00-00:00" is the whole day
with_players = "never"     # never, below:5 or allowed
```

> [!NOTE]
> The installer itself, which also does the updates, is not updated by itself yet. Run a newer installer to replace it. Your settings and identity stay.

## Public, private or protected

- **Public:** the Hubs list your server. The node finds more Hubs by itself, so the server stays visible when some disappear. Everybody can learn its address, and this cannot be undone.
- **Private:** no Hub is told. Invitations do not exist yet, so players cannot join for now.
- **Protected:** the Hubs list your server with the address of a [relay](../crates/crustline-relay/README.md), which forwards the players. Only whoever runs the relay learns your address. You need a relay first, best on a second machine of your own.

To install a protected server, add `--relay '<address>:7445#<RelayID>'` to the command, and give as `--address` where the machine reaches the game, such as `127.0.0.1:27015`. Such a node does not update by itself, not even when the update is important, because the Hubs would see its address. The [README of the node](../crates/crustline-node/README.md#protected-server) has the details.

## Your own Hub

A Hub is off by default. A large project can run one beside its server:

```sh
sudo crustline-setup hub on
```

The Hub gets a recovery phrase of its own and needs TCP port 8443. It synchronizes with the Hubs that your server uses, and passes on the signed updates. `crustline-setup status` shows its address, which you can give to others.

If your server is public, the Hub finds more Hubs by itself and announces its address, so that others find it too. If your server is private, it does neither.

To store only servers of your own game, add its identifier to `config/crustd.toml` and restart the node:

```toml
[hub]
enabled = true
games = ["org.example.game"]
```

## Move to another machine

Install the node on the new machine, choose *Move an existing server here*, and enter the recovery phrase. The ServerID stays the same. The key on the old machine stops working as soon as the Hubs hear of the new one.

## Install without questions

For scripts and hosting panels, give all answers as options:

```sh
sudo ./crustline-setup-linux-x86_64 install --repo-id e109ad2c1dea4df4142750d69423249c35cca875e29f6d9a7e8d9af9932107e4 \
    --name "My server" --game org.example.game --address 192.0.2.7:27015 \
    --max-players 50 --visibility public --phrase-to /root/crustline-phrase.txt \
    --update-with-players allowed
```

`--phrase-to` writes the recovery phrase to a file that only you can read. Move it to a safe place and delete the file. Without `--visibility`, the server is private. With `--updates manual`, regular updates are left to you. Without `--update-with-players allowed`, a node that cannot see the players installs only important updates by itself. For SA-MP and open.mp, leave out `--name` and `--max-players`, and add `--query-encoding windows-1251` if the name has Cyrillic letters.

## Not included yet

- updates of the installer by itself;
- finding the public address and forwarding ports on a home router;
- a check from outside that players can reach the server;
- ARM processors, and Linux without systemd other than in Docker.
