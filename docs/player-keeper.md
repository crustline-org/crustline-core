# The keeper: the player's secret out of reach of launchers

The secret of a player opens their accounts on every server. Until now the launcher held it, so a dishonest launcher, or any other program of the same person, could copy it once and be that player for ever. The keeper takes it away from them: a Windows service holds the secret, and programs get signatures from it.

This document records what was decided, how it works, what it cannot do and what is built so far.

## Decisions

| | Decision |
|---|---|
| K1 | The secret is held by a system service, not by a launcher and not by a library inside the game. Mods and cheats run in the process of the game and can read everything there. |
| K2 | It is the service that does the [device check](device-check.md) already. The player installs one service and is asked once. |
| K3 | The service never gives the secret to an ordinary program. It checks that a server has proven its identity and returns one signature, which is good for one attempt on one server. |
| K4 | The 24 words are shown and entered only in a window that runs as an administrator. Windows keeps ordinary programs from reading such a window or typing into it. |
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
| `words` | An administrator | The secret, which the window shows as 24 words |
| `restore` | An administrator | Nothing. Refused if there is a player already |
| `forget` | An administrator | Nothing |

A program cannot hand a secret of its own choice to the service without an administrator. Otherwise a dishonest launcher could put in one that it knows.

Secrets are files in `%ProgramFiles%\Crustline players`, one for each person and network. Only the system and administrators can open that directory. It is below `%ProgramFiles%` because nobody else can create a directory of that name there first. Removing the service leaves it in place.

A program talks only to a pipe that belongs to the system or to administrators, so another program cannot pretend to be the service.

## For the player

Run in a window opened with "Run as administrator":

```text
crustline-chip.exe player show    --network 0011223344556677
crustline-chip.exe player restore --network 0011223344556677
crustline-chip.exe player forget  --network 0011223344556677
```

If somebody else's administrator account is used, add `--person` with the identifier that `whoami /user` prints for the player.

`crustline create-player --keeper` makes a player in the keeper. A player from before moves in two steps: `player restore` with the 24 words, then `crustline move-player`. The second one compares the keys and removes the secret from the old file only if they are the same.

## What it cannot do

| Attack | Result |
|---|---|
| A launcher copies the secret | Prevented |
| A launcher asks for signatures while it runs on the computer | **Possible.** It can sign in as the player, but only from this computer and only as long as it runs there |
| A launcher draws a false window and asks for the 24 words | **Possible.** Only the player can notice. The words belong nowhere but in the window that Windows asks about |
| The secret was copied before the move | **Not repaired.** The player needs a new secret and is a new player on every server |
| A program with administrator rights, or somebody who takes out an unencrypted disk | Can read the secret |

## What is built

| Part | State |
|---|---|
| Storing secrets, checking the server, signing | Built, tested on every system |
| The pipe, who asks, the directory | Built for Windows, tested on Windows in CI |
| Commands to show, enter and forget the words | Built, in a console window |
| Signing in through the keeper with `crustline` | Built |
| The launcher | Not built. It still keeps the secret itself |
| A window with buttons for the words | Not built |
| Signed programs | Not built. Windows shows an unknown publisher |
| The module in the game | Not built |

## Open questions

| | Question |
|---|---|
| Q1 | Should the chip encrypt the stored secret for itself? It would protect a stolen disk. After a reset of the chip, only the 24 words would help. |
| Q2 | How does the keeper tell the player's own module from another program? Until it can, every program of the person may ask for signatures. |
