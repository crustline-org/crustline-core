# crust-release

Prepares, signs and publishes Crustline releases as [TUF](https://theupdateframework.io/) metadata. It works on local directories and needs no network, so a release does not depend on any hosting service.

> [!WARNING]
> **Proof of concept, for test keys only.** Private keys are plain files. Hardware keys are not supported yet, and no real release has been made with this tool.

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

`demo/repo` can now be offered by any static file server.

## Commands

| Command | Purpose |
|---|---|
| `test-key` | Generate a P-256 or Ed25519 key pair for tests |
| `init` | Stage a new repository from a [profile](profiles/poc.toml) |
| `add-release` | Stage files for a channel |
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
| A key counts once, and its identifier must belong to it | A repeated key would lower the threshold |
| Metadata of one role stays within 8192 bytes | Some networks stall a connection after a small amount of data |
| `timestamp.json` is written last | Clients start from it, so they never see a half-published release |

With three platforms per release, each release adds about 750 bytes to its channel. Old releases are removed with `add-release --drop VERSION`.

## Not included yet

- hardware keys;
- replacing keys or changing thresholds, and renewing root and targets metadata before they expire;
- release requirements such as database schema and protocol versions;
- hashes of file fragments for resumable downloads.

## Development

```sh
uv run pytest
uv run ruff check
uv run ruff format --check
```
