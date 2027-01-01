# crust-release

Prepares, signs and publishes Crustline releases as [TUF](https://theupdateframework.io/) metadata. It works on local directories and needs no network, so a release does not depend on any hosting service.

> [!WARNING]
> **Proof of concept, for test keys only.** Hardware keys have been tried only with a software token, and no real release has been made with this tool.

## How a release is made

```mermaid
flowchart LR
    add["add-release<br/>stage the files"] --> copy["Copy the staging<br/>directory to each signer"]
    copy --> a["Alice: sign"]
    copy --> b["Bob: sign"]
    a --> merge["merge<br/>collect signatures"]
    b --> merge
    merge --> publish["publish<br/>check, then release"]
```

Each signer is shown the version, type, size and hash of every new file, and can compare it with a build of their own. `publish` refuses a release that lacks signatures. It then checks the result with the client from python-tuf, exactly as an updater would see it, before anything becomes visible.

## Try it

You need [uv](https://docs.astral.sh/uv/). Run these commands in this directory:

```sh
mkdir -p demo && cp profiles/poc.toml demo/
for name in alice bob carol online-1 online-2; do
    uv run crust-release test-key $name --out demo/keys
done

# Create the repository. The priority channel needs all three signatures.
dirs="--repo demo/repo --staging demo/staging"
uv run crust-release init $dirs --profile demo/poc.toml
for name in alice bob carol; do
    uv run crust-release sign $dirs --key demo/keys/$name.pem
done
uv run crust-release publish $dirs --online-key demo/keys/online-1.pem

# Release a file. Two of three signatures are enough for a regular release.
echo "a program" > demo/crustd
uv run crust-release add-release $dirs --channel stable --version 1.0.0 \
    --artifact linux-x86_64=demo/crustd
for name in alice bob; do
    uv run crust-release sign $dirs --key demo/keys/$name.pem \
        --built stable/crustd-1.0.0-linux-x86_64=demo/crustd
done
uv run crust-release publish $dirs --online-key demo/keys/online-1.pem
uv run crust-release status $dirs
```

`status` shows the release, and `demo/repo` can now be offered by any static file server, or sent to Hubs with [`crust-offer`](../crates/crust-mirror/README.md).

## Commands

| Command | Purpose |
|---|---|
| `test-key` | Generate a P-256 or Ed25519 key pair for tests |
| `tpm-key` | Create a key [in the TPM of a Windows computer](#without-hardware-keys) |
| `delete-tpm-key` | Delete such a key, for example after a trial |
| `file-key` | Create a key in an [encrypted file](#without-hardware-keys), such as on a USB drive |
| `import-key` | Read a public key from a [hardware token](#hardware-keys) or a TPM |
| `init` | Stage a new repository from a [profile](profiles/poc.toml) |
| `add-release` | Stage files for a channel |
| `change-keys` | Stage the keys and thresholds of a changed profile |
| `renew` | Stage new versions of roles with a later expiry date |
| `review` | Show what is staged and who has signed it |
| `sign` | Review, optionally compare with your own build, and sign |
| `merge` | Take over signatures from a copy of the staging directory |
| `publish` | Check signatures, sign snapshot and timestamp, and release |
| `refresh` | Renew the timestamp; meant to run daily |
| `verify` | Check a repository as a client would |
| `status` | Show the published state |

## Rules it enforces

| Rule | Reason |
|---|---|
| Each channel names files only in its own directory: `stable/`, `stable-priority/` | A client learns the type of a release from its path, because TUF clients do not report which role signed a file |
| `MANDATORY` and `CRITICAL` releases go only to `stable-priority` | They need a higher threshold |
| A version is published once and never changes | Two nodes that run the same version run the same file |
| Every release has a [description](#release-descriptions) of at most 4096 bytes | An updater must know what a release requires before installing it |
| A key counts once, and its identifier must belong to it | A repeated key would lower the threshold |
| Metadata of one role stays within 8192 bytes | Some networks stall a connection after a small amount of data |
| `timestamp.json` is written last | Clients start from it, so they never see a half-published release |

## Hardware keys

A private key can stay on a token that offers PKCS#11, such as a YubiKey with a P-256 key in PIV slot 9c. Name the driver of the token, then use an address wherever a key file is expected:

```sh
export PYKCS11LIB=/usr/lib/x86_64-linux-gnu/libykcs11.so
uv run --extra hsm crust-release import-key alice --out demo/keys --key hsm:2
uv run --extra hsm crust-release sign $dirs --key hsm:2
```

The number is the PKCS#11 identifier of the key, and slot 9c is number 2. With several tokens connected, add the label of one: `"hsm:2?label=YubiKey+PIV+%23123"`, where `%23` stands for `#`. The tool asks for the PIN once per command and never repeats a wrong one.

The tests use [SoftHSM](https://github.com/softhsm/SoftHSMv2) through the same interface. They need the packages `softhsm2` and `opensc`, and are skipped without them. On Windows, the tests of TPM keys use the software key store of Windows, which has the same interface but no PIN window. A real TPM with its PIN window has been tried by hand on one Windows laptop.

## Without hardware keys

Until everyone who signs has a hardware token, a closed test can use what a normal Windows computer offers. The profile [`solo.toml`](profiles/solo.toml) is made for one person. Two of these three keys must sign:

| Key | Place | Protected by |
|---|---|---|
| `laptop` | The TPM 2.0 of the computer. It cannot be copied | A PIN, which Windows asks for in its own window |
| `usb-1` | An encrypted file on a USB drive, used for signing | A generated passphrase on paper |
| `usb-2` | The same on a second drive, kept in another place | Another passphrase on paper |

```powershell
uv tool install C:\path\to\crustline-core\release
mkdir C:\crustline-release
cd C:\crustline-release
copy C:\path\to\crustline-core\release\profiles\solo.toml .

crust-release tpm-key laptop
crust-release tpm-key online --no-pin
crust-release file-key usb-1 --private E:\
crust-release file-key usb-2 --private F:\

crust-release init --profile solo.toml
crust-release sign --key tpm:laptop
crust-release sign --key E:\usb-1.pem
crust-release publish --online-key tpm:online
```

Without other options, the tool uses the directories `keys`, `repo` and `staging` in the current directory. Copy `keys`, `repo` and the profile to both drives after each release, because a change of keys needs them. None of them is secret.

Run the `file-key` commands one at a time. Each shows a passphrase on a screen of its own, which disappears afterwards so that it cannot be copied along with the output, and asks you to type it once.

The key `online` signs only the freshness of the metadata. It has no PIN, so that a scheduled task can run `refresh` every day.

| Event | Consequence |
|---|---|
| The computer is lost, or its TPM is cleared | The keys `laptop` and `online` are gone. [Replace them](#replacing-keys) with the signatures of both drives. Nodes follow by themselves |
| One drive or its passphrase is lost | Replace it with the signatures of the other two keys |
| Two of the three keys are lost | The repository cannot be continued, and every node needs a new RepoID |
| Malware runs on the computer while two keys sign there | It can have its own files signed. Only signers with separate computers prevent this |

One person is not enough for a public release, because the signers are meant to check each other. Hardware tokens and further people take over the places in the profile later, and nodes do not have to be reinstalled.

The TPM signs with P-256. Make a trial release first, because TPMs differ, and remove its keys with `delete-tpm-key`.

## Replacing keys

Edit the profile, then stage the difference. Everything after that works as for a release:

```sh
uv run crust-release change-keys $dirs --profile demo/poc.toml
```

Only the roles that the change affects are staged, and the review shows who leaves and who joins. A new root needs enough signatures of the **previous** keys and of the **new** ones, so neither side can act alone. An online key is replaced the same way, and the next `publish` uses the new one. Nodes and Hubs follow the change by themselves, even from the very first root.

If fewer than the required number of previous keys remain, the repository cannot be continued. Nodes then need a new RepoID from their operators.

Offline metadata expires too, and nodes stop accepting releases when it does. Renew it in time:

```sh
uv run crust-release renew $dirs --role root --role targets --role stable --role stable-priority
```

`status` shows the expiry dates.

## Approved servers

A launcher can show only the servers that its owner has approved, in the owner's order. `approve` signs that list. It has nothing to do with releases and touches no repository, so give it a key of its own:

```sh
crust-release tpm-key servers
crust-release approve servers.txt --network 0011223344556677 --key tpm:servers --out approved.json
```

`servers.txt` has a ServerID and a name in each line, the first server on top. `crustd id` prints the ServerID of a node. The command shows what is new and what is gone, and asks before it signs. Launchers never go back to an older list, so to undo a change, sign the old servers again.

A server can change its texts and pictures at any time. To show only pictures that you have approved, and to let new servers in by themselves, give a JSON file in place of `servers.txt`:

```json
{
  "open": true,
  "refused": ["<ServerID>"],
  "rejected": ["<SHA-256>"],
  "servers": [{
    "id": "…", "name": "Quiet Shore",
    "cards": [{
      "game": "org.example.game", "summary": "A town by the sea", "picture": "<SHA-256>",
      "screen": { "picture": null }, "project": { "id": "…", "picture": "<SHA-256>" },
      "edited": ["picture"]
    }]
  }]
}
```

- `open` also shows servers that the list does not name: with their own texts, without pictures and below those of the list. One with the `name` of a server in the list is not shown.
- `refused` has servers that are never shown.
- A card has the approved pictures. `name`, `mode` and `summary`, also those of the `project`, replace the word of the server. Without them it stays, and an empty text shows nothing.
- `rejected`, and `edited` with the pictures that you have put in place of those of the server, change nothing for players. They tell the owner of a server what became of a picture.

Without `open`, a server or a game that is not named is not shown, and a server without `cards` shows whatever it says.

The list has only the SHA-256 of a picture. Launchers look for the file, which has the hash as its name, first in the folders of `--pictures https://…/`, then on the Hubs, then in `pictures/` beside the list. A Hub can [carry the list](../crates/crustline-hub/README.md#the-list-of-approved-servers), too, up to 256 KiB. The [desk](../crates/crustline-desk/README.md) does all this.

## Release descriptions

All platforms of a release share one small file, which `add-release` writes:

```text
stable/crustd-1.2.0-linux-x86_64
stable/crustd-1.2.0-windows-x86_64
stable/crustd-1.2.0.json
```

```json
{
  "component": "crustd",
  "version": "1.2.0",
  "release": {
    "type": "REGULAR"
  },
  "requires": {
    "min_secure_version": "1.1.3"
  }
}
```

The metadata lists the description like any other file, by size and hash, so the signatures of the channel cover it. Mirrors must carry it: an updater does not install a release whose description it cannot verify.

`--min-secure-version` declares that everything older is insecure. Updaters remember the highest value they have seen and never install anything below it.

Keeping these fields out of the metadata leaves room for more releases. A release for three platforms adds about 560 bytes to its channel. Old releases are removed with `add-release --drop VERSION`.

## Not included yet

- adding or removing channels;
- requirements other than `min_secure_version`, such as database schema and protocol versions;
- hashes of file fragments for resumable downloads.

## Development

```sh
uv run pytest
uv run ruff check
uv run ruff format --check
```
