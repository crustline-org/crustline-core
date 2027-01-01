# The keeper: the player's secret out of reach of launchers

The secret of a player opens their accounts on every server. Until now the launcher held it, so a dishonest launcher, or any other program of the same person, could copy it once and be that player for ever. The keeper takes it away from them: a Windows service holds the secret, and programs get signatures from it.

This document records what was decided, how it works, what it cannot do and what is built so far.

## Decisions

| | Decision |
|---|---|
| K1 | The secret is held by a system service, not by a launcher and not by a library inside the game. Mods and cheats run in the process of the game and can read everything there. |
| K2 | It is the service that does the [device check](device-check.md) already. The player installs one service and is asked once. |
| K3 | The service never gives the secret to an ordinary program. It checks that a server has proven its identity and returns one signature, which is good for one attempt on one server. |
| K4 | The 24 words are shown and entered only in a window that runs as an administrator. Windows keeps ordinary programs from reading such a window or typing into it, and the window is left out of screenshots while words are in it. |
| K5 | The 24 words and the keys of the player stay the same, so every server recognizes a player who moves to the keeper. |
| K6 | The list of servers is drawn by a module in the game, which asks the Hubs itself. The module holds no secret and asks the keeper to sign in. This is the next step and not part of the keeper. |

## Alternatives

| Alternative | Why not |
|---|---|
| The secret in the module inside the game | Any mod in the same process can read it |
| A separate program of the same person | Any other program of that person can read its files and its memory |
| The secret inside the TPM chip | The chip cannot derive the key for each server. It can still encrypt the stored secret for itself, which is an open question below |

## How it works

```mermaid
sequenceDiagram
    participant P as Launcher or game
    participant K as Keeper (service)
    participant S as Node of the server
    P->>S: Random number
    S-->>P: Random number, signature of the server
    P->>K: The attempt and the signature of the server
    K->>K: Is this really the server? Derive the key for it
    K-->>P: Signature of the player, for this attempt only
    P->>S: Signature of the player
```

The service listens on the pipe `\\.\pipe\crustline-player`. Windows tells it which person asks, and it uses only the secret of that person.

| Request | Who may ask | Answer |
|---|---|---|
| `create` | Every program of the person | Nothing. The service makes the secret itself, and refuses if there is one |
| `key` | Every program of the person | The public key of the player for one server |
| `sign` | Every program of the person | The signature for one attempt, if the server has proven itself |
| `look` | Every program of the person. An administrator for somebody else | Whether there is a player, or one that was offered |
| `offer` | Every program of the person | Nothing. The service remembers the secret, but does not use it |
| `accept` | An administrator | Nothing. The secret that was offered becomes the player |
| `words` | An administrator | The secret, which the window shows as 24 words |
| `restore` | An administrator | Nothing. Refused if there is a player already |
| `forget` | An administrator | Nothing |

A program cannot hand a secret of its own choice to the service without an administrator. Otherwise a dishonest launcher could put in one that it knows. For the same reason, an offer waits until the player accepts it in the window. The window tells new players to refuse.

Secrets are files in `%ProgramFiles%\Crustline players`, one for each person and network. Only the system and administrators can open that directory. It is below `%ProgramFiles%` because nobody else can create a directory of that name there first. Removing the service leaves it in place.

A program talks only to a pipe that belongs to the system or to administrators, so another program cannot pretend to be the service.

## For the player

One window does everything with the words: it makes a player, shows the words, takes them in and removes the player.

```text
crustline-chip.exe player --network 0011223344556677
```

A launcher opens it with `crustline_chip::windows::elevated::open`, and Windows asks the player for permission. In a console, "Run as administrator" is needed. The window speaks English and Russian (`--language ru`).

With `--install`, the window first puts the service in, so that a new player is asked by Windows only once. The launcher uses its own copy of the program for that, and the installed one from then on, which only administrators can replace.

If somebody else's administrator account is used, the launcher says whose player it is with `--person`.

### Players from before

| Who has the secret | What happens |
|---|---|
| A launcher | It offers the player to the service, and the player accepts in the window. The 24 words are not needed |
| A file of `crustline` | The player enters the 24 words in the window, then runs `crustline move-player` |

In both cases the program compares the keys and removes the secret from its file only if they are the same. Accounts on servers stay the same.

`crustline create-player --keeper` makes a new player in the keeper.

## What it cannot do

| Attack | Result |
|---|---|
| A launcher copies the secret | Prevented |
| A launcher asks for signatures while it runs on the computer | **Possible.** It can sign in as the player, but only from this computer and only as long as it runs there |
| A launcher draws a false window and asks for the 24 words | **Possible.** Only the player can notice. The words belong nowhere but in the window that Windows asks about |
| A dishonest launcher offers a player that it has made, and the person accepts it | **Possible.** It knows that secret. The window warns, and only somebody who has not played before is at risk |
| The secret was copied before the move | **Not repaired.** The player needs a new secret and is a new player on every server |
| A program with administrator rights, or somebody who takes out an unencrypted disk | Can read the secret |

## What is built

| Part | State |
|---|---|
| Storing secrets, checking the server, signing | Built, tested on every system |
| The pipe, who asks, the directory | Built for Windows, tested on Windows in CI |
| The window for the words | Built, tested on Windows in CI |
| Signing in through the keeper with `crustline` | Built |
| The launcher | In [crustline-launcher](https://github.com/crustline-org/crustline-launcher) |
| Signed programs | Not built. Windows shows an unknown publisher |
| The module in the game | Not built |

## Open questions

| | Question |
|---|---|
| Q1 | Should the chip encrypt the stored secret for itself? It would protect a stolen disk. After a reset of the chip, only the 24 words would help. |
| Q2 | How does the keeper tell the player's own module from another program? Until it can, every program of the person may ask for signatures. |
