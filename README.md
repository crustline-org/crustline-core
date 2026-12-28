<p>
<picture>
  <source media="(max-width: 600px) and (prefers-color-scheme: dark)" srcset="docs/images/hero-dark-phone.svg">
  <source media="(max-width: 600px)" srcset="docs/images/hero-light-phone.svg">
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/hero-dark.svg">
  <img src="docs/images/hero-light.svg" width="100%" alt="Crustline. Switch off our Hub. Your server stays on the list. Animation: a game server tells three independent Hubs about itself. Hub A is switched off, and players still see the server through Hubs B and C.">
</picture>
</p>

You run a game server. The list where players find it, the accounts, the bans and the updates often belong to somebody else.

**Crustline moves them to your side.** It is a small program that runs beside your game server. It puts the server on several independent lists, lets players in without a password, and keeps bans on your machine. There is no account to create and nobody to ask for permission.

You do not have to believe any of this. Every promise below ends with a way to check it.

> [!IMPORTANT]
> **Crustline is early.** The first release, 0.1.0, [can be installed](docs/installation.md), and it is meant for owners who want to try it with us. You can also [run the whole network on your own computer](#break-it-yourself) and try to break it. See also [what is missing](#what-is-missing).

## A day without us

On 25 December 2026, we switched off our first Hub for a day. A Hub is a server list that anybody can run. One was left, on another continent. The servers and players were ours too. This is what happened next:

| UTC | |
|---|---|
| **16:26:34** | Our first Hub is switched off. |
| **16:26:40** | A player opens the server list. It is there. |
| **16:26:42** | A player joins a server they know, **without asking any Hub**. Signed in after 0.93 s. |
| **16:26:43** | A test update of Crustline is published and installed, through the Hub that is left. |
| **16:27:19** | Somebody starts a new server. It is on the list after 2.7 s. |
| **16:27:23** | A new player joins it. Signed in after 1.69 s. |
| **24 hours later** | Both servers are still listed, and players still get in. Nothing was restarted. |

**Check it:** [conditions and all measurements](docs/measurements.md#without-the-first-hub), including what went wrong.

## Six bad evenings

### 1. The server list goes down

Your node announces the server to up to five Hubs, and to each of them directly. If one fails, the others do not notice. If it stays away, your node looks for a replacement by itself. Players who have joined before do not need a list at all, because their program remembers your address.

This is the panel of a server that has just lost a Hub:

<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/panel-overview-dark.png">
  <img src="docs/images/panel-overview-light.png" width="100%" alt="Owner panel of the example server Driftline Roleplay: 37 of 200 players online, 2 of 3 Hubs show the server. The Hub hub.northwind.example does not answer, the other two list the server.">
</picture>
</p>

**Check it:** [`a_server_moves_to_other_hubs_when_some_disappear`](crates/crustline-node/tests/finding.rs) and [`a_player_who_knew_one_hub_does_not_need_it_any_more`](crates/crustline-node/tests/finding.rs)

### 2. Your host closes your account

Your server is not an address. It is a key, and 24 words on paper bring it back on any machine. Type them in at a new host, and it is the same server for your players, with a new address. We moved one from Amsterdam to Brazil like this while every Hub was off.

The words do not contain your player list. That is one file, `accounts.db`, so back it up.

**Check it:** [`the_phrase_moves_a_server_to_another_machine`](crates/crustline-node/tests/network.rs) and [the move between continents](docs/measurements.md#announce-sign-in-move)

### 3. Somebody ruins the game for everyone

Click **Ban**. The player sees your reason and is out of the running game. In our automatic checks with an open.mp server, that took less than half a second.

<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/panel-ban-dark.png">
  <img src="docs/images/panel-ban-light.png" width="100%" alt="Dialog in the owner panel: Ban this player, reason Speed hack, length 7 days, buttons Cancel and Ban player.">
</picture>
</p>

A new nickname does not help them, because you ban a key and not a name. A new identity does: no system without real names can prevent that, and we do not claim to.

**Check it:** [`check.py`](adapters/open-mp/tests/check.py) bans a player on an official open.mp server, on Linux and Windows

### 4. Somebody pretends to be you, or your admin

A Hub cannot change your server's name or address, because your node signs them. A copy at another address cannot pass as your server, because players check its key before they sign in. And whoever takes your admin's nickname still has another key, which is how your server recognizes people. No password can leak from your server, because it never gets one. Every server sees a different key, so servers cannot compare their player lists either.

**Check it:** [`a_hub_cannot_change_a_record`](crates/crustline-node/tests/network.rs), [`another_server_at_the_address_is_noticed`](crates/crustline-node/tests/sign_in.rs) and [`an_intercepted_sign_in_cannot_be_repeated`](crates/crustline-node/tests/sign_in.rs)

### 5. An update breaks everything

You choose whether regular updates are installed at night or only by you. Important ones, which close a security hole or keep servers compatible, [are always installed](docs/installation.md#updates), at most a day or a week later. They need more signatures. A new version is on trial for 10 minutes. If players cannot sign in, the version before returns by itself in about two minutes. Your game server keeps running all the time.

**Check it:** [`check.py`](packaging/tests/check.py) publishes a broken version, an interrupted one and a working one, on Linux and Windows

### 6. We disappear

Then your server, your players and your bans are still yours, and the other Hubs go on. Nothing that runs asks us for permission. Anybody can run a Hub, also you, beside your game server:

```sh
sudo crustline-setup hub on
```

What would end with us are the updates that we sign. The code is under [Apache-2.0](LICENSE), so others can go on and sign their own. A [specification](docs/spec/README.md) for independent programs is being written.

**Check it:** the next section switches off every Hub

## Break it yourself

This starts two Hubs, game servers and players as separate programs on your computer. Then it switches the Hubs off, moves a server and restores an old backup. You need Linux, Git, [Rust](https://rustup.rs), a C compiler and Python 3.10.

```sh
git clone https://github.com/crustline-org/crustline-core
cd crustline-core
cargo build --workspace
python3 tools/experiments/rehearse.py target/debug
```

Building took a minute on 4 processor cores. The rest takes about 6 seconds:

```text
E1, E2  passed: both Hubs list the server after 0.4 s
E3      passed: the player signs in with a key
E4      passed: same ServerID on a new machine from the phrase alone, all Hubs off
E5      passed: signed in at the new address 0.3 s after the move
E6      passed: a server published only at Hub A is listed by Hub B after 0.3 s
E6      passed: Hub B is complete 0.2 s after an old copy was restored, and A follows it
E9      passed: Hub A is switched off, and Hub B still lists every server
E10     passed: saved address without Hubs, and a new server and a new player with Hub B alone
```

Then open [the script](tools/experiments/rehearse.py) and make it worse. If you find a way to break the network, [tell us](https://github.com/crustline-org/crustline-core/issues).

## What it asks of you

| | |
|---|---|
| **Your game** | Stays as it is, with its mods. Only sign-in needs an addition to the game server |
| **Memory** | 7 to 15 MB for each program, [measured](docs/measurements.md#without-the-first-hub) on the first network |
| **Network** | One open port, 7443: TCP for players who sign in, and UDP if they enter the game through the node |
| **System** | 64-bit Linux, 64-bit Windows or Docker |

How much you get depends on your game:

| Your server | Shown on the Hubs | Sign-in and bans in the game |
|---|---|---|
| **open.mp** | Name and players are read from the game, nothing to install in it | With a [ready component](adapters/open-mp/README.md) |
| **SA-MP** | The same way, but not yet tried with an original server | No |
| **FasterMP** | With the name you give it. A [ready script](adapters/fastermp/README.md) tells the number of players | Bans through the same script, not yet tried with the real game |
| **AmericasM** | With the name you give it. A [ready script](adapters/americasm/README.md) tells the number of players | Bans through the same script, not yet tried with the real game |
| **VI:MP** | Name and players are read from the game | Bans through a [ready script](adapters/vi-mp/README.md), not yet tried with the real game |
| **Any other** | With the name you give it | Through a [C library](docs/sdk.md) or a [local web API](docs/local-api.md) |

## What is missing

You should know this before you plan with Crustline.

- **More than one signer.** Release 0.1.0 is signed by one person with two of three keys. Hardware keys and further people will take their places.
- **A real San Andreas.** Sign-in works with official open.mp servers and programs that speak the game's network protocol. Nobody has entered with the real game yet.
- **Strangers.** Our two Hubs on the internet belong to one person. The network proves itself only when others run Hubs too.
- **A server browser with windows and buttons.** The player's program in this repository runs in a terminal.
- **Invitations.** A private server is not listed anywhere, and players cannot join it yet.

**Can it hide the address of your server?** Yes, if you choose *Protected* and have a [relay](crates/crustline-relay/README.md): a second machine that players connect to instead. Whoever runs it knows your address, and the first version is new. A *public* server shows its address to everyone.

And one thing that Crustline does not do: it does not stop attacks that flood your connection. A relay takes them in place of your server, but it can be flooded as well. Your host is still the one to protect you there.

**Do you want to be told when it is ready?** Choose **Watch → Custom → Releases** at the top of this page.

## Look inside

| You want to | Read |
|---|---|
| See what an installation will look like | [Install a node](docs/installation.md) |
| Connect your own game | [Library for games](docs/sdk.md) or [local API](docs/local-api.md) |
| Hide the address of your server | [Crustline relay](crates/crustline-relay/README.md) |
| Run a Hub | [Crustline Hub](crates/crustline-hub/README.md) |
| Know how it works and whom you trust with what | [Architecture](docs/architecture.md) |
| Write your own implementation | [Specification](docs/spec/README.md) |
| See every decision and its reason | [Architecture plan](docs/plan/README.md) |
| Know what comes next | [Roadmap](docs/roadmap.md) |

[All documentation](docs/README.md) · [Licenses](LICENSING.md) · [crustline.online](https://crustline.online)
