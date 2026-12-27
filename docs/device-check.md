# Device check and bans by device

A ban by player key alone is easy to escape: the banned player creates a new key and signs in as a new player. The device check ties a player to the TPM 2.0 chip of their computer, so that a ban can follow the machine and not only the key.

This document records what was decided, how the check works, what it cannot do and what is built so far.

## Decisions

| | Decision |
|---|---|
| D1 | The defence against ban evasion is a check of the TPM 2.0 chip in the player's computer. |
| D2 | The check is on by default. A server owner can turn it off. The client tells the player before sign-in whether a server requires it. |
| D3 | Servers with the check accept only chips certified by a hardware manufacturer. Virtual machines have no such certificate and are refused. |
| D4 | Servers exchange ban records through a Hub. An administrator sees where a device is banned, why and until when. |
| D5 | A ban by device and a ban record in a Hub always expire. |
| D6 | Linking to third-party accounts is not built by the project. An owner who wants it plugs in their own check through the identity mapping interface ([plan, 6.5](plan/06-players.md)). |
| D7 | On Windows the client installs a small system service once. It performs the one step that Windows reserves for administrators. The game creates and keeps the keys and does everything else itself. The player sees one prompt at installation and none per server. |

These decisions replace two statements of the plan, section 6.7: that device fingerprinting is not part of the core, and that sharing bans between servers is not part of the core.

## How the check works

Every chip carries an endorsement key that never leaves it, and a certificate for that key signed by the chip's manufacturer.

| Step | When | What happens |
|---|---|---|
| 1 | First sign-in on a server | The client sends the endorsement certificate and the public area of an attestation key it created in the chip. |
| 2 | First sign-in | The node checks the certificate chain up to a manufacturer root it trusts. |
| 3 | First sign-in | The node wraps a random secret so that only this chip, holding this attestation key, can unwrap it. The client returns the secret. This is credential activation. |
| 4 | First sign-in | The attestation key certifies an ordinary signing key of the same chip, the login key. An attestation key cannot sign outside data itself. |
| 5 | Every sign-in | The login key signs the sign-in transcript ([plan, 6.8](plan/06-players.md)). |

Steps 1 to 4 run once for each pair of device and server and take 15 to 30 seconds on the machine measured, mostly key creation, so they run in the background. Step 5 takes about a quarter of a second.

The node stores a keyed hash of the endorsement key, not the key: `device_hash = HMAC-SHA-256(server salt, endorsement key)`. A device is not a way to sign in. Several people can play from one computer with different accounts. It is a condition of entry and the anchor of a ban.

## The exchange between the client and the node

The message formats are provisional, like the rest of the sign-in.

**Enrollment**, once for each pair of computer and server, on the node's sign-in address. Requests and answers are CBOR.

| Request | The client sends | The node answers |
|---|---|---|
| `POST /crustline/v1/device/begin` | An array: the endorsement certificate, an array of the certificates up to the manufacturer's root, the public area of the attestation key | A map: `0` an identifier of the enrollment, `1` and `2` the wrapped secret, `3` a nonce, `4` when the enrollment ends |
| `POST /crustline/v1/device/finish` | An array: the identifier, the secret the chip unwrapped, the public area of the login key, the chip's certification of it over the nonce, the signature of the certification | A map: `0` the name of the login key |

An enrollment gets one answer and two minutes. The node keeps the name of the login key, its public area and the keyed hash of the endorsement key. It does not keep the certificate.

**Sign-in.** The answer to `join/begin` has the field `5` set to true when the server checks devices, so the player knows before answering. `join/finish` then carries a fifth value: an array of the name of the login key and the chip's signature. What the chip signs names the server, the attempt and the player, so the signature cannot be used again or by another player of the same computer.

| Outcome | Status |
|---|---|
| The sign-in shows no device, or one that is not enrolled here | 428, with the reason. The client enrolls and tries again |
| The signature of the chip is wrong | 403 |
| A ban reaches the computer | 403, with the reason and the term of the ban, as for a banned player |

## On the player's computer

Only Windows is supported so far. The code is in `crates/crustline-chip`.

| Part | Runs as | What it does |
|---|---|---|
| The game or the launcher | The player | Reads the certificates of the chip. Creates an attestation key and a login key in the chip. Certifies the login key. Signs every sign-in |
| The service `CrustlineDeviceCheck` | The system | Unwraps the secret of a server (step 3). For the device check, nothing else |

The keys are two files beside the player's other settings, in `%LOCALAPPDATA%\Crustline\device`. The chip has encrypted them for itself, so they are of no use on another computer. If the chip does not take them any more, for example after it was reset, the game makes new ones, and each server asks the computer to enroll again. The computer is still the same one to the server, because that follows from the endorsement key.

The service exists because Windows lets only the system and administrators use the endorsement key. It listens on the pipe `\\.\pipe\crustline-chip`, which people who have signed in at the computer may use. A request carries an attestation key and the challenge of a server, and the answer is the secret. For the device check it keeps nothing between requests. The same service also [keeps the secret of the player](player-keeper.md), on another pipe.

Windows keeps this step from ordinary programs so that a program cannot show somebody which computer it runs on without the user knowing. Once the service is installed, any program of a signed-in user can prove to a server it chooses that it runs on this computer. That is the price of D7, and the player agrees to it when they install the service.

`crustline-chip.exe install`, run as an administrator, copies the program to `%ProgramFiles%\Crustline device check`, where only administrators can replace it, and registers the service. `crustline-chip.exe uninstall` removes both, but not the [players](player-keeper.md).

`tools/device-trial` puts the chip of a computer through the whole check, with the program in the place of the server.

## For the owner

The check is a setting of the node:

```toml
[devices]
check = "tpm2"
roots = "tpm-roots"
```

`roots` is a directory with the certificates of the chip manufacturers the owner trusts: files in DER form that end with `.der`, `.cer` or `.crt`. Whatever one of them has issued passes, so a certificate of a software or virtual chip must never be put there. A subdirectory `between` may hold certificates that manufacturers issued below those. Computers do not always send every certificate between their chip and a root, and the node fills the gap from there; these are not trusted by themselves. Until a list ships with the node, the owner collects all of them.

The check is **off unless turned on**. The decision is that it will be on by default, but the program for players cannot answer the check yet, so turning it on today keeps every player out.

## What it cannot do

Evasion stops being free. It does not become impossible.

| What the banned player does | Cost |
|---|---|
| Creates a new player key | Does not help: the device is the same |
| Uses a virtual machine or a software chip | Does not help: no manufacturer certificate |
| Modifies the client | Does not help: the key cannot be read out of the chip |
| Swaps a discrete TPM module on a board that has a socket for one | Low. The cheapest way around |
| Uses another processor or another computer | High |
| Attacks the chip itself | Rare skill |
| Plays on a server with the check turned off, or on a modified node | None. That is the owner's choice, and the client shows it |

Who is left out on servers that require the check: computers without TPM 2.0 or with it disabled, Macs, virtual machines and cloud gaming services.

A second-hand computer can carry the previous owner's ban. That is why a ban by device always expires and why an administrator can lift it from one device without lifting it from the account.

## What changes in the project's promises

| Before | After |
|---|---|
| Servers cannot match one player between themselves | True for servers with the check turned off. A server with the check sees the endorsement key of the computer, and servers of one Hub can recognise the same computer. Player keys still differ on every server |
| A Hub knows nothing about players | A Hub stores pseudonyms of banned devices with a category, a reason and an expiry. It learns nothing about players who are not banned, nor who signs in where |

## What is built

The crate [`crustline-device`](../crates/crustline-device) is the verifier's half of steps 3, 4 and 5. It never talks to a chip and runs on any machine.

| Part | State |
|---|---|
| Wrapping the secret for credential activation | Built. Tested against a software stand-in written from the TPM 2.0 specification |
| Checking the certification of the login key and the login signature | Built. Same tests, and a certification and a signature recorded from a hardware chip |
| Accepting only keys the chip created and will not export | Built |
| Step 2, the certificate chain up to a manufacturer root | Built. An issuer is found by its name or by the identifier of its key, and proven by the signature: chips with Microsoft Pluton name their issuer differently than the issuer's own certificate does. Tested with certificates of a made-up manufacturer, including such a renamed issuer, a forger who claims the identifier of the manufacturer's key, and a software chip that signs its own certificate. Revocation is not checked |
| The list of manufacturer roots a node trusts | Not built. The check takes the roots from its caller |
| The client's half | The library enrolls the computer and signs in with the chip. Tested end to end against a node with the software stand-in |
| The chip on Windows, and the service | Built, in `crates/crustline-chip`. The commands are tested against a stand-in that answers as a chip behind Windows does, and the pipe on Windows itself. Run on one hardware chip, see below. No installer of a game installs the service yet |
| The chip on Linux | Not built |
| Use of the check in the node at sign-in, the owner's setting | Built: enrollment, the chip's signature at sign-in, bans that follow the computer. Off unless the owner turns it on. Sign-in through the game's own connection does not carry the chip's signature yet |
| Bans by device | Built in the node. The panel does not show computers yet, and the two terms are not settings yet |
| Ban records in a Hub | Not built |

## What was measured, and what was not

One laptop: Windows 11, a Microsoft Pluton chip in an AMD processor.

| Check | Result |
|---|---|
| Reading the endorsement key and its certificate without administrator rights | Works |
| Creating an attestation key without administrator rights | Works, 5 to 18 seconds |
| Credential activation without administrator rights | **Refused by Windows** |
| Credential activation with administrator rights | Works, 0.6 seconds. A changed challenge, a challenge for another attestation key and a challenge for a key outside the chip are all refused |
| Certifying the login key and signing with it without administrator rights | Works, about 0.25 seconds per signature |
| Credential activation run as the system account, as a service would | Works, 8 runs of 8, 0.2 to 0.7 seconds each |
| The game creates its login key without administrator rights and the system side certifies it | Works. The game then signs each sign-in itself, about 0.3 seconds |
| A normal program opening keys that belong to the system side | Refused, access denied |
| The programs of this repository: `tools/device-trial` with the installed service, twice | Passes. The service installs, runs as the system and uninstalls without a trace |
| The first enrollment of a computer | 6 to 7 seconds, nearly all of it the chip making its two keys. One key took between 1.6 and 14 seconds over several runs, so the player has to be shown that something happens |
| Unwrapping the secret through the service | 0.3 seconds |
| Certifying the login key | 0.3 seconds |
| A signature at each later sign-in | 0.25 seconds |
| The certificate chain of that chip, with one of its own certificates taken as the root | Holds, once issuers are found by their key. Windows has three certificates for the chip. The one above them and the manufacturer's root are not among them |

Not measured yet:

- an installed service surviving a restart. The system account was tried through a one-time task, not a real service;
- this crate's activation challenge against a real chip. The same parameters passed on the chip from a separate script, and the crate's checks of certification and signature pass on statements recorded from the chip;
- chips of other manufacturers, other machines, Linux;
- the certificate chain of a real chip. On the machine measured the manufacturer's root was not in the Windows store and was not obtained, so the chain check has only seen made-up certificates.

## Open questions

| | Question |
|---|---|
| O1 | Answered on one machine, with the programs of this repository: the service unwraps, the game owns the keys and signs. Still open: the installed service and the saved keys across a restart, and other machines, above all chips of Intel and discrete modules. |
| O2 | Do all firmware chips of Intel and AMD carry their endorsement certificate locally, or must it be fetched from the manufacturer? |
| O3 | Access to the chip on Linux without root. |
| O4 | Whether storing a device hash and passing ban records between projects is lawful under data protection law. A lawyer has to answer. |
| O5 | Who maintains the list of manufacturer roots and how it is updated. On the one chip tried, Windows does not have the whole chain up to the root, so the list also has to carry the certificates between a root and what computers send. |
| O6 | The longest term of a ban by device and of a ban record, and whether a foreign ban is shown to the administrator or refuses entry. Proposed: 365 days, shown only. Both are settings. |
